//! `job cardtrader-off-sale-audit [--seller=<uid>] [--apply] [--statuses=<csv>]
//!   [--sealed-only] [--via-outbox] [--unlink] [--csv=<path>]`
//!
//! An off-sale listing must not stay for sale on CardTrader. `inactive`,
//! `sold_out` and `paused` are all off sale (`cardtrader::push::off_sale`), and
//! a reconcile already destroys a ghost — a live CardTrader product whose only
//! Pokoin listing is off sale — when it runs exclusively and destructively.
//! This job is the manual, auditable pass over that same invariant: it lists
//! every off-sale listing that is still linked to a CardTrader product, says
//! whether the product is still live on CardTrader (`live_ghost`) or already
//! gone (`stale_db_link`), and with `--apply` cleans up.
//!
//! A dry run unless `--apply`. One `/products/export` read per seller; a write
//! is refused when the export had rows it could not read (it cannot say what is
//! live then). Direct mode zeroes quantity and destroys at most 5 a second,
//! treating a 404 as gone and stopping at the first 429 (a rerun continues);
//! `--via-outbox` queues the same destroy through `public.marketplace_outbox`
//! instead of writing CardTrader here. A product with an `active` sibling is
//! never touched: the sibling is still selling it.
use super::{accounts_firestore, clipped, text, Options};
use anyhow::{bail, Context, Result};
use pokoin_external::cardtrader::{integration, sync_core};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// At most five CardTrader writes a second in direct mode (`fee_once`).
const CT_MIN_INTERVAL: Duration = Duration::from_millis(200);

/// The statuses an audit may consider. `paused` is off sale too, so it is here
/// by default; `active` is not, and is rejected.
const ALLOWED_STATUSES: [&str; 3] = ["inactive", "paused", "sold_out"];
const DEFAULT_STATUSES: &str = "inactive,paused,sold_out";

const OUTBOX_INSERT_SQL: &str = "insert into public.marketplace_outbox (event_type, aggregate_id, payload, idempotency_key) values ($1, $2, $3::jsonb, $4) on conflict (idempotency_key) where processed_at is null and idempotency_key is not null do nothing returning id";
const OUTBOX_NOTIFY_SQL: &str = "select pg_notify('pokoin_outbox', $1)";
const MARK_LINK_MISSING_SQL: &str = "update public.marketplace_cardtrader_product_links set missing_from_ct = true, last_ct_quantity = 0, updated_at = now() where seller_uid = $1 and ct_product_id = $2";
const UNLINK_SQL: &str = "update public.marketplace_user_listings set source_listing_id = '', updated_at = now() where id = $1::uuid and source_listing_id = $2";

/// Parse `--statuses=<csv>` into a validated, de-duplicated list. An absent or
/// empty value is the default (all three off-sale statuses); anything outside
/// the allow-list, or a list that ends up empty, is an error.
pub fn parse_statuses(raw: Option<&str>) -> Result<Vec<String>> {
    let raw = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_STATUSES);
    let mut statuses = Vec::new();
    for part in raw.split(',') {
        let status = part.trim();
        if status.is_empty() {
            continue;
        }
        if !ALLOWED_STATUSES.contains(&status) {
            bail!("--statuses='{status}' is not off sale; allowed: inactive, paused, sold_out");
        }
        if !statuses.iter().any(|s| s == status) {
            statuses.push(status.to_string());
        }
    }
    if statuses.is_empty() {
        bail!("--statuses needs at least one of: inactive, paused, sold_out");
    }
    Ok(statuses)
}

/// Whether an off-sale listing's CardTrader product is still live there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Classification {
    /// The product is live on CardTrader now: a ghost still for sale.
    LiveGhost,
    /// The product is gone from CardTrader: a stale link to clean up.
    StaleDbLink,
}
impl Classification {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LiveGhost => "live_ghost",
            Self::StaleDbLink => "stale_db_link",
        }
    }
}

/// One off-sale listing the audit will report on and, with `--apply`, act on.
#[derive(Debug, Clone)]
pub struct AuditEntry {
    pub listing_id: String,
    pub ct_product_id: String,
    pub status: String,
    pub sealed: bool,
    pub card_name: String,
    pub price_pkn: f64,
    pub source_listing_id: String,
    pub classification: Classification,
    /// The product's live quantity on CardTrader, 0 for a stale link.
    pub ct_quantity: i64,
}

/// Classify the queried rows: drop a row whose product an `active` sibling is
/// still selling, drop a non-sealed row when `--sealed-only`, and mark each
/// survivor `LiveGhost` (its product is in the export) or `StaleDbLink` (gone).
pub fn plan_entries(
    rows: &[Value],
    live: &HashMap<String, i64>,
    sealed_only: bool,
) -> Vec<AuditEntry> {
    rows.iter()
        .filter_map(|row| {
            if row
                .get("has_active_sibling")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                return None;
            }
            let sealed = row.get("sealed").and_then(Value::as_bool).unwrap_or(false);
            if sealed_only && !sealed {
                return None;
            }
            let ct_product_id = row
                .get("ct_product_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if ct_product_id.is_empty() {
                return None;
            }
            let (classification, ct_quantity) = match live.get(ct_product_id) {
                Some(quantity) => (Classification::LiveGhost, *quantity),
                None => (Classification::StaleDbLink, 0),
            };
            Some(AuditEntry {
                listing_id: row
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                ct_product_id: ct_product_id.to_string(),
                status: row
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                sealed,
                card_name: row
                    .get("card_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                price_pkn: row.get("price_pkn").and_then(Value::as_f64).unwrap_or(0.0),
                source_listing_id: row
                    .get("source_listing_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                classification,
                ct_quantity,
            })
        })
        .collect()
}

/// The off-sale listings of one seller, each with its CardTrader product id and
/// whether an `active` sibling is still selling that product. The statuses are
/// inlined from the validated allow-list; `--sealed-only` adds the filter.
fn off_sale_sql(statuses: &[String], sealed_only: bool) -> String {
    let status_list = statuses
        .iter()
        .map(|s| format!("'{s}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let sealed_clause = if sealed_only {
        "\n      and listing.sealed"
    } else {
        ""
    };
    format!(
        r#"
        with off_sale as (
          select listing.id, listing.seller_uid, listing.status, listing.sealed,
                 listing.source_listing_id, listing.card_name, listing.quantity_available,
                 listing.price_pkn::float8 as price_pkn,
                 case
                   when listing.source_listing_id ~ '^ct:[0-9]+$' then substr(listing.source_listing_id, 4)
                   else (select link.ct_product_id
                         from public.marketplace_cardtrader_product_links as link
                         where link.listing_id = listing.id and link.missing_from_ct = false
                         limit 1)
                 end as ct_product_id
          from public.marketplace_user_listings as listing
          where listing.seller_uid = $1
            and listing.status in ({status_list}){sealed_clause}
            and (listing.source_listing_id ~ '^ct:[0-9]+$'
                 or exists (select 1 from public.marketplace_cardtrader_product_links as link
                            where link.listing_id = listing.id and link.missing_from_ct = false))
        )
        select os.id::text as id, os.seller_uid, os.status, os.sealed, os.source_listing_id,
               os.card_name, os.quantity_available, os.price_pkn, os.ct_product_id,
               exists (select 1 from public.marketplace_user_listings as sib
                       where sib.seller_uid = os.seller_uid and sib.status = 'active'
                         and sib.quantity_available > 0
                         and sib.source_listing_id = 'ct:' || os.ct_product_id
                         and sib.id <> os.id) as has_active_sibling
        from off_sale as os
        where os.ct_product_id is not null and os.ct_product_id <> ''
        order by os.status, os.card_name, os.id
    "#
    )
}

fn bump(summary: &mut Value, key: &str) {
    summary[key] = json!(summary[key].as_i64().unwrap_or(0) + 1);
}

fn push_error(summary: &mut Value, entry: &AuditEntry, reason: &str) {
    if let Some(errors) = summary["errors"].as_array_mut() {
        if errors.len() < 20 {
            errors.push(json!({"listingId": entry.listing_id, "productId": entry.ct_product_id, "reason": clipped(reason, 500)}));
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

fn planned_action(entry: &AuditEntry, options: &Options) -> &'static str {
    if !options.apply {
        return "report";
    }
    match entry.classification {
        Classification::LiveGhost if options.via_outbox => "queue_destroy",
        Classification::LiveGhost => "destroy",
        Classification::StaleDbLink => "mark_link_missing",
    }
}

/// A CardTrader-connected seller uid, or `None` when the row is not connected.
fn connected_uid(row: &Value) -> Option<String> {
    if row.get("provider").and_then(Value::as_str) != Some("cardtrader") {
        return None;
    }
    if row.get("enabled") != Some(&Value::Bool(true)) {
        return None;
    }
    let uid = text(row.get("uid")).trim().to_string();
    if uid.is_empty() {
        None
    } else {
        Some(uid)
    }
}

async fn connected_sellers() -> Result<Vec<String>> {
    let firestore = accounts_firestore()?;
    let docs = firestore
        .run_query(&pokoin_accounts::firestore::Query::collection(
            "seller_integrations",
        ))
        .await?;
    let mut sellers = Vec::new();
    for doc in docs.iter() {
        if let Some(uid) = connected_uid(&doc.to_plain_json()) {
            sellers.push(uid);
        }
    }
    Ok(sellers)
}

/// Queue the destroy through the outbox, exactly as an unlist would: the
/// consumer sees `destroyCardtrader` with a `sourceListingId` and destroys the
/// product. The idempotency key is stable per listing, so a rerun never queues
/// the same destroy twice while the first is still unprocessed.
async fn queue_outbox(
    state: &pokoin_external::DomainState,
    seller: &str,
    entry: &AuditEntry,
) -> Result<()> {
    let source = sync_core::ct_source_listing_id(&entry.ct_product_id);
    let idempotency_key = format!("listing.changed:{}:off-sale-audit", entry.listing_id);
    let payload = json!({
        "cardId": "",
        "game": "pokemon",
        "sellerUid": seller,
        "listingId": entry.listing_id,
        "quantityAvailable": entry.ct_quantity as f64,
        "status": entry.status,
        "mutation": "LISTING_DELETED",
        "wantsCardtrader": false,
        "destroyCardtrader": true,
        "sourceListingId": source,
        "steps": {},
    });
    let rows = state
        .db
        .write(
            "pokemon",
            OUTBOX_INSERT_SQL,
            &[
                json!("listing.changed"),
                json!(entry.listing_id),
                json!(payload),
                json!(idempotency_key),
            ],
        )
        .await?;
    let id = text(rows.first().and_then(|row| row.get("id")));
    if !id.is_empty() {
        let _ = state
            .db
            .write("pokemon", OUTBOX_NOTIFY_SQL, &[json!(id)])
            .await;
    }
    Ok(())
}

async fn mark_link_missing(
    state: &pokoin_external::DomainState,
    seller: &str,
    ct_product_id: &str,
) -> Result<()> {
    state
        .db
        .write(
            "pokemon",
            MARK_LINK_MISSING_SQL,
            &[json!(seller), json!(ct_product_id)],
        )
        .await?;
    Ok(())
}

async fn unlink_row(state: &pokoin_external::DomainState, entry: &AuditEntry) -> Result<()> {
    state
        .db
        .write(
            "pokemon",
            UNLINK_SQL,
            &[json!(entry.listing_id), json!(entry.source_listing_id)],
        )
        .await?;
    Ok(())
}

async fn audit_seller(
    state: &pokoin_external::DomainState,
    seller: &str,
    sql: &str,
    options: &Options,
    statuses: &[String],
) -> Result<Value> {
    let token = integration::decrypt_integration_token(state.firestore.as_ref(), seller).await?;
    let export = state.cardtrader.fetch_products_export(&token).await?;
    if export.unparsed_rows > 0 {
        bail!(
            "the CardTrader export had {} rows it could not read; refusing to classify or write",
            export.unparsed_rows
        );
    }
    let live: HashMap<String, i64> = export
        .products
        .iter()
        .map(|p| (p.id.clone(), p.quantity))
        .collect();
    let rows = state.db.query("pokemon", sql, &[json!(seller)]).await?;
    let entries = plan_entries(&rows, &live, options.sealed_only);

    let mut summary = json!({
        "seller": seller, "apply": options.apply, "viaOutbox": options.via_outbox,
        "unlink": options.unlink, "sealedOnly": options.sealed_only, "statuses": statuses,
        "offSale": rows.len(), "audited": entries.len(),
        "liveGhost": 0, "staleDbLink": 0,
        "destroyed": 0, "gone": 0, "queued": 0, "failed": 0,
        "linksMarkedMissing": 0, "unlinked": 0,
        "stoppedBy": "done", "errors": [], "sample": [],
    });
    for entry in &entries {
        match entry.classification {
            Classification::LiveGhost => bump(&mut summary, "liveGhost"),
            Classification::StaleDbLink => bump(&mut summary, "staleDbLink"),
        }
    }
    summary["sample"] = json!(entries
        .iter()
        .take(10)
        .map(|e| json!({
            "listingId": e.listing_id, "ctProductId": e.ct_product_id, "status": e.status,
            "sealed": e.sealed, "cardName": e.card_name, "classification": e.classification.as_str(),
            "ctQuantity": e.ct_quantity, "pricePkn": e.price_pkn,
        }))
        .collect::<Vec<_>>());

    if let Some(path) = &options.csv {
        let mut out = String::from("seller_uid,ct_product_id,listing_id,status,sealed,card_name,classification,ct_quantity,price_pkn,action\n");
        for entry in &entries {
            out.push_str(
                &[
                    csv_cell(seller),
                    csv_cell(&entry.ct_product_id),
                    csv_cell(&entry.listing_id),
                    csv_cell(&entry.status),
                    csv_cell(if entry.sealed { "true" } else { "false" }),
                    csv_cell(&entry.card_name),
                    csv_cell(entry.classification.as_str()),
                    csv_cell(&entry.ct_quantity.to_string()),
                    csv_cell(&entry.price_pkn.to_string()),
                    csv_cell(planned_action(entry, options)),
                ]
                .join(","),
            );
            out.push('\n');
        }
        std::fs::write(path, out).with_context(|| format!("writing {path}"))?;
        summary["csv"] = json!(path);
    }

    if options.apply {
        for entry in &entries {
            // A product confirmed gone: destroyed here, or already absent from
            // CardTrader. Its link is stale and its row can be detached.
            let mut confirmed_gone = false;
            match entry.classification {
                Classification::LiveGhost => {
                    if options.via_outbox {
                        match queue_outbox(state, seller, entry).await {
                            Ok(()) => bump(&mut summary, "queued"),
                            Err(error) => push_error(&mut summary, entry, &error.to_string()),
                        }
                    } else {
                        let started = Instant::now();
                        let _ = state
                            .cardtrader
                            .update_product(&token, &entry.ct_product_id, json!({"quantity": 0}))
                            .await;
                        match state
                            .cardtrader
                            .destroy_product(&token, &entry.ct_product_id)
                            .await
                        {
                            Ok(_) => {
                                bump(&mut summary, "destroyed");
                                confirmed_gone = true;
                            }
                            Err(error) if error.code.as_deref() == Some("cardtrader_http_404") => {
                                bump(&mut summary, "gone");
                                confirmed_gone = true;
                            }
                            Err(error) if error.code.as_deref() == Some("cardtrader_http_429") => {
                                summary["stoppedBy"] = json!("rate_limited");
                                break;
                            }
                            Err(error) => {
                                bump(&mut summary, "failed");
                                push_error(&mut summary, entry, &error.message);
                            }
                        }
                        let spent = started.elapsed();
                        if spent < CT_MIN_INTERVAL {
                            tokio::time::sleep(CT_MIN_INTERVAL - spent).await;
                        }
                    }
                }
                Classification::StaleDbLink => confirmed_gone = true,
            }
            if confirmed_gone {
                match mark_link_missing(state, seller, &entry.ct_product_id).await {
                    Ok(()) => bump(&mut summary, "linksMarkedMissing"),
                    Err(error) => push_error(&mut summary, entry, &error.to_string()),
                }
                if options.unlink && entry.source_listing_id.starts_with("ct:") {
                    match unlink_row(state, entry).await {
                        Ok(()) => bump(&mut summary, "unlinked"),
                        Err(error) => push_error(&mut summary, entry, &error.to_string()),
                    }
                }
            }
        }
    }
    Ok(summary)
}

pub(super) async fn run(options: &Options) -> Result<()> {
    let statuses = parse_statuses(options.statuses.as_deref())?;
    let sql = off_sale_sql(&statuses, options.sealed_only);
    let sellers = match options.seller.clone() {
        Some(uid) => {
            let uid = uid.trim().to_string();
            if uid.is_empty() {
                bail!("--seller=<uid> is required");
            }
            vec![uid]
        }
        None => connected_sellers().await?,
    };
    let state = pokoin_external::DomainState::from_env(2).await?;
    for seller in &sellers {
        let summary = audit_seller(&state, seller, &sql, options, &statuses).await?;
        println!("cardtrader off-sale audit {summary}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{parse_statuses, plan_entries, Classification, DEFAULT_STATUSES};
    use serde_json::{json, Value};
    use std::collections::HashMap;

    fn row(ct: &str, sealed: bool, sibling: bool) -> Value {
        json!({
            "id": "11111111-1111-1111-1111-111111111111",
            "seller_uid": "u1",
            "status": "inactive",
            "sealed": sealed,
            "source_listing_id": format!("ct:{ct}"),
            "card_name": "Espurr",
            "quantity_available": 1,
            "price_pkn": 400.0,
            "ct_product_id": ct,
            "has_active_sibling": sibling,
        })
    }

    fn live(ids: &[(&str, i64)]) -> HashMap<String, i64> {
        ids.iter()
            .map(|(key, value)| (key.to_string(), *value))
            .collect()
    }

    #[test]
    fn parse_statuses_defaults_to_all_three_off_sale() {
        assert_eq!(DEFAULT_STATUSES, "inactive,paused,sold_out");
        assert_eq!(
            parse_statuses(None).unwrap(),
            vec!["inactive", "paused", "sold_out"]
        );
        assert_eq!(
            parse_statuses(Some("")).unwrap(),
            vec!["inactive", "paused", "sold_out"]
        );
    }

    #[test]
    fn parse_statuses_trims_and_dedupes() {
        assert_eq!(
            parse_statuses(Some("inactive, paused ,inactive")).unwrap(),
            vec!["inactive", "paused"]
        );
    }

    #[test]
    fn parse_statuses_rejects_a_live_status() {
        assert!(parse_statuses(Some("active")).is_err());
        assert!(parse_statuses(Some("inactive,active")).is_err());
    }

    #[test]
    fn parse_statuses_rejects_a_list_with_no_status() {
        assert!(parse_statuses(Some(" , ")).is_err());
    }

    #[test]
    fn a_product_live_on_cardtrader_is_a_ghost() {
        let entries = plan_entries(
            &[row("900001", false, false)],
            &live(&[("900001", 3)]),
            false,
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].classification, Classification::LiveGhost);
        assert_eq!(entries[0].ct_quantity, 3);
        assert_eq!(entries[0].ct_product_id, "900001");
    }

    #[test]
    fn a_product_gone_from_cardtrader_is_a_stale_link() {
        let entries = plan_entries(&[row("900001", false, false)], &live(&[]), false);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].classification, Classification::StaleDbLink);
        assert_eq!(entries[0].ct_quantity, 0);
    }

    #[test]
    fn an_active_sibling_keeps_the_product_for_sale() {
        let entries = plan_entries(
            &[row("900001", false, true)],
            &live(&[("900001", 3)]),
            false,
        );
        assert!(entries.is_empty());
    }

    #[test]
    fn sealed_only_drops_non_sealed_rows() {
        let rows = vec![row("900001", false, false), row("900002", true, false)];
        let entries = plan_entries(&rows, &live(&[("900001", 1), ("900002", 1)]), true);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].ct_product_id, "900002");
    }

    #[test]
    fn a_row_without_a_ct_product_is_skipped() {
        let mut blank = row("", false, false);
        blank["ct_product_id"] = json!("");
        assert!(plan_entries(&[blank], &live(&[]), false).is_empty());
    }
}
