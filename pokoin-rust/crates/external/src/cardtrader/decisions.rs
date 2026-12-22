//! Ask-and-remember decisions for CardTrader reconcile (docs/CARDTRADER_SELLER_SYNC.md).
//!
//! A reconcile that finds a CardTrader product with no active Pokoin listing
//! (CT-only) or one whose only Pokoin listing is off sale never force-imports it
//! nor auto-destroys it. It records a `pending` row in
//! `public.cardtrader_sync_decisions`, sends ONE batched Poko prompt, and honours
//! the seller's remembered choice on every later sync. Every helper here treats a
//! missing table (Postgres 42P01, migration 167 not applied) as "no decisions",
//! never a crash.

#![allow(clippy::result_large_err)]

use std::collections::HashMap;

use serde::Serialize;
use serde_json::{json, Value};

use crate::db::DbPools;
use crate::error::{clean_text_value, f64_field, i64_field, ApiResult};
use crate::firebase::{firestore_now_timestamp, FirestoreStore};

/// The four choices a seller can make about an undecided CT mismatch. `Pending`
/// is the default (recorded, not yet chosen); the rest are remembered decisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncDecision {
    Pending,
    ImportToPokoin,
    KeepCtOnly,
    RemoveFromCt,
}

impl SyncDecision {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::ImportToPokoin => "import_to_pokoin",
            Self::KeepCtOnly => "keep_ct_only",
            Self::RemoveFromCt => "remove_from_ct",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "pending" => Some(Self::Pending),
            "import_to_pokoin" => Some(Self::ImportToPokoin),
            "keep_ct_only" => Some(Self::KeepCtOnly),
            "remove_from_ct" => Some(Self::RemoveFromCt),
            _ => None,
        }
    }

    /// `parse`, falling back to `Pending` for an unknown or empty value (a row
    /// read back from the database always has one of the four; a request body
    /// might not, and the caller validates that separately).
    pub fn from_str_lossy(value: &str) -> Self {
        Self::parse(value).unwrap_or(Self::Pending)
    }
}

impl Serialize for SyncDecision {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

/// Why a CT product is a mismatch: `CtOnly` (never on Pokoin) or
/// `OffSaleOnPokoin` (a Pokoin listing exists but is inactive/paused/sold-out).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MismatchKind {
    CtOnly,
    OffSaleOnPokoin,
}

impl MismatchKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CtOnly => "ct_only",
            Self::OffSaleOnPokoin => "off_sale_on_pokoin",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "ct_only" => Some(Self::CtOnly),
            "off_sale_on_pokoin" => Some(Self::OffSaleOnPokoin),
            _ => None,
        }
    }
}

impl Serialize for MismatchKind {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

/// One decision row, camelCase on the wire (the GET endpoint and the Poko
/// metadata both read this shape).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecisionRecord {
    pub ct_product_id: String,
    pub blueprint_id: String,
    pub card_id: String,
    pub game: String,
    pub card_name: String,
    pub set_name: String,
    pub card_image_url: String,
    pub condition: String,
    pub language: String,
    pub ct_quantity: i64,
    pub ct_price_pkn: f64,
    pub sealed: bool,
    pub mismatch_kind: MismatchKind,
    pub existing_listing_id: Option<String>,
    pub decision: SyncDecision,
    pub resolved_at: Option<String>,
    pub notified_event_id: String,
    pub notified_at: Option<String>,
    pub decided_at: Option<String>,
    pub last_seen_at: String,
}

/// A CT product queued for the batched Poko prompt: enough to render the card
/// preview and to record the mismatch without re-deriving it later.
#[derive(Clone, Debug)]
pub struct PendingPromptCandidate {
    pub ct_product_id: String,
    pub blueprint_id: String,
    pub card_id: String,
    pub game: String,
    pub card_name: String,
    pub set_name: String,
    pub card_image_url: String,
    pub condition: String,
    pub language: String,
    pub ct_quantity: i64,
    pub ct_price_pkn: f64,
    pub sealed: bool,
    pub mismatch_kind: MismatchKind,
    pub existing_listing_id: Option<String>,
}

impl PendingPromptCandidate {
    /// The `poko_chat` card preview shape (what [`crate::accounts`]'s
    /// `clean_cards` emits, so the web client renders it like any other card).
    fn to_card(&self) -> Value {
        let path = if self.card_id.is_empty() {
            String::new()
        } else {
            format!("/marketplace/en/cards/{}", self.card_id)
        };
        json!({
            "kind": "card",
            "cardId": self.card_id,
            "name": self.card_name,
            "cardName": self.card_name,
            "setName": self.set_name,
            "condition": self.condition,
            "language": self.language,
            "canonicalPath": path,
            "path": path,
            "imageUrl": self.card_image_url,
            "pricePkn": pkn_num(self.ct_price_pkn),
            "game": self.game,
        })
    }
}

/// A JS number without a decimal point when integral (mirrors poko_chat's `num`).
fn pkn_num(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9.007_199_254_740_992e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

const LOAD_ALL_SQL: &str = "select ct_product_id, blueprint_id, pokoin_card_id, marketplace_game, \
     card_name, set_name, card_image_url, condition, language, ct_quantity, ct_price_pkn, \
     sealed, mismatch_kind, existing_listing_id, decision, resolved_at, notified_event_id, \
     notified_at, decided_at, last_seen_at \
     from public.cardtrader_sync_decisions where seller_uid = $1";

const LIST_SQL: &str = "select ct_product_id, blueprint_id, pokoin_card_id, marketplace_game, \
     card_name, set_name, card_image_url, condition, language, ct_quantity, ct_price_pkn, \
     sealed, mismatch_kind, existing_listing_id, decision, resolved_at, notified_event_id, \
     notified_at, decided_at, last_seen_at \
     from public.cardtrader_sync_decisions \
     where seller_uid = $1 and ($2::text is null or decision = $2::text) \
     order by last_seen_at desc limit $3";

/// Record (or refresh) one pending mismatch. On conflict the metadata is updated
/// but `decision`, `resolved_at`, `notified_at` and `decided_at` are left alone,
/// so a remembered choice is never clobbered back to pending. Returns true only
/// when the row is still pending and not yet notified — the caller sends the
/// batched prompt exactly then.
const UPSERT_PENDING_SQL: &str = "insert into public.cardtrader_sync_decisions ( \
     seller_uid, ct_product_id, blueprint_id, pokoin_card_id, marketplace_game, \
     card_name, set_name, card_image_url, condition, language, ct_quantity, ct_price_pkn, \
     sealed, mismatch_kind, existing_listing_id, decision, first_seen_at, last_seen_at, updated_at \
     ) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15::uuid, 'pending', now(), now(), now()) \
     on conflict (seller_uid, ct_product_id) do update set \
     blueprint_id = excluded.blueprint_id, \
     pokoin_card_id = excluded.pokoin_card_id, \
     marketplace_game = excluded.marketplace_game, \
     card_name = excluded.card_name, \
     set_name = excluded.set_name, \
     card_image_url = excluded.card_image_url, \
     condition = excluded.condition, \
     language = excluded.language, \
     ct_quantity = excluded.ct_quantity, \
     ct_price_pkn = excluded.ct_price_pkn, \
     sealed = excluded.sealed, \
     mismatch_kind = excluded.mismatch_kind, \
     existing_listing_id = excluded.existing_listing_id, \
     last_seen_at = now(), \
     updated_at = now() \
     returning decision, notified_at";

const MARK_NOTIFIED_SQL: &str = "update public.cardtrader_sync_decisions \
     set notified_event_id = $3, notified_at = now(), updated_at = now() \
     where seller_uid = $1 and ct_product_id = ANY($2::text[])";

const MARK_RESOLVED_SQL: &str = "update public.cardtrader_sync_decisions \
     set resolved_at = now(), updated_at = now() \
     where seller_uid = $1 and ct_product_id = $2";

/// Delete only `pending` rows a complete export no longer contains. A remembered
/// decision (import/keep/remove) is never touched, so an old choice survives even
/// when the product leaves the export.
const PRUNE_ABSENT_PENDING_SQL: &str = "delete from public.cardtrader_sync_decisions \
     where seller_uid = $1 and decision = 'pending' and not (ct_product_id = ANY($2::text[])) \
     returning ct_product_id";

/// Persist a seller's choice. Upserting keeps a remembered decision for a product
/// that was never recorded (a skeleton row) instead of losing the click; an
/// existing row keeps its metadata and only the decision moves.
const SAVE_DECISION_SQL: &str = "insert into public.cardtrader_sync_decisions ( \
     seller_uid, ct_product_id, decision, decided_at, updated_at) \
     values ($1, $2, $3, now(), now()) \
     on conflict (seller_uid, ct_product_id) do update set \
     decision = excluded.decision, decided_at = now(), updated_at = now() \
     returning ct_product_id, blueprint_id, pokoin_card_id, marketplace_game, \
     card_name, set_name, card_image_url, condition, language, ct_quantity, ct_price_pkn, \
     sealed, mismatch_kind, existing_listing_id, decision, resolved_at, notified_event_id, \
     notified_at, decided_at, last_seen_at";

fn opt_text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// A database row (node-pg typing) → [`DecisionRecord`].
fn record_from_row(row: &Value) -> DecisionRecord {
    DecisionRecord {
        ct_product_id: clean_text_value(row.get("ct_product_id").unwrap_or(&Value::Null), 80),
        blueprint_id: clean_text_value(row.get("blueprint_id").unwrap_or(&Value::Null), 80),
        card_id: clean_text_value(row.get("pokoin_card_id").unwrap_or(&Value::Null), 80),
        game: clean_text_value(row.get("marketplace_game").unwrap_or(&Value::Null), 40),
        card_name: clean_text_value(row.get("card_name").unwrap_or(&Value::Null), 240),
        set_name: clean_text_value(row.get("set_name").unwrap_or(&Value::Null), 240),
        card_image_url: clean_text_value(row.get("card_image_url").unwrap_or(&Value::Null), 500),
        condition: clean_text_value(row.get("condition").unwrap_or(&Value::Null), 20),
        language: clean_text_value(row.get("language").unwrap_or(&Value::Null), 12),
        ct_quantity: i64_field(row, &["ct_quantity"]).unwrap_or(0),
        ct_price_pkn: f64_field(row, &["ct_price_pkn"]).unwrap_or(0.0),
        sealed: row.get("sealed").and_then(Value::as_bool).unwrap_or(false),
        mismatch_kind: MismatchKind::parse(&clean_text_value(
            row.get("mismatch_kind").unwrap_or(&Value::Null),
            40,
        ))
        .unwrap_or(MismatchKind::CtOnly),
        existing_listing_id: row
            .get("existing_listing_id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|id| !id.is_empty()),
        decision: SyncDecision::from_str_lossy(&clean_text_value(
            row.get("decision").unwrap_or(&Value::Null),
            40,
        )),
        resolved_at: opt_text(row.get("resolved_at")),
        notified_event_id: clean_text_value(
            row.get("notified_event_id").unwrap_or(&Value::Null),
            80,
        ),
        notified_at: opt_text(row.get("notified_at")),
        decided_at: opt_text(row.get("decided_at")),
        last_seen_at: clean_text_value(row.get("last_seen_at").unwrap_or(&Value::Null), 40),
    }
}

/// Every decision row for a seller, keyed by `ct_product_id` (reconcile reads
/// this once to honour remembered choices). Empty when the table is missing.
pub async fn load_decisions(
    db: &DbPools,
    seller_uid: &str,
) -> ApiResult<HashMap<String, DecisionRecord>> {
    match db
        .write("pokemon", LOAD_ALL_SQL, &[json!(seller_uid)])
        .await
    {
        Ok(rows) => {
            let mut map = HashMap::with_capacity(rows.len());
            for row in &rows {
                let record = record_from_row(row);
                map.insert(record.ct_product_id.clone(), record);
            }
            Ok(map)
        }
        Err(error) if error.is_table_missing() => Ok(HashMap::new()),
        Err(error) => Err(error),
    }
}

/// The decisions for the GET endpoint. `status_filter` `None` lists every row,
/// `Some("pending")` (the default) only the undecided ones.
pub async fn list_decisions(
    db: &DbPools,
    seller_uid: &str,
    status_filter: Option<&str>,
    limit: i64,
) -> ApiResult<Vec<DecisionRecord>> {
    let filter = status_filter
        .map(|status| json!(status))
        .unwrap_or(Value::Null);
    match db
        .write(
            "pokemon",
            LIST_SQL,
            &[json!(seller_uid), filter, json!(limit)],
        )
        .await
    {
        Ok(rows) => Ok(rows.iter().map(record_from_row).collect()),
        Err(error) if error.is_table_missing() => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Record (or refresh) one pending mismatch; true when the caller should notify
/// (the row is pending and not yet notified).
pub async fn upsert_pending_mismatch(
    db: &DbPools,
    seller_uid: &str,
    item: &PendingPromptCandidate,
) -> ApiResult<bool> {
    let existing = item
        .existing_listing_id
        .as_deref()
        .map(|listing_id| json!(listing_id))
        .unwrap_or(Value::Null);
    let params = [
        json!(seller_uid),
        json!(item.ct_product_id),
        json!(item.blueprint_id),
        json!(item.card_id),
        json!(item.game),
        json!(item.card_name),
        json!(item.set_name),
        json!(item.card_image_url),
        json!(item.condition),
        json!(item.language),
        json!(item.ct_quantity),
        json!(item.ct_price_pkn),
        json!(item.sealed),
        json!(item.mismatch_kind.as_str()),
        existing,
    ];
    match db.write("pokemon", UPSERT_PENDING_SQL, &params).await {
        Ok(rows) => {
            let row = rows.first();
            let decision = row
                .and_then(|r| r.get("decision"))
                .and_then(Value::as_str)
                .unwrap_or("pending");
            let notified = row
                .and_then(|r| r.get("notified_at"))
                .cloned()
                .unwrap_or(Value::Null);
            Ok(decision == "pending" && notified.is_null())
        }
        Err(error) if error.is_table_missing() => Ok(false),
        Err(error) => Err(error),
    }
}

/// Stamp the batched prompt's event id on each notified product, so later
/// reconciles do not re-ask.
pub async fn mark_notified(
    db: &DbPools,
    seller_uid: &str,
    ct_product_ids: &[String],
    event_id: &str,
) -> ApiResult<()> {
    if ct_product_ids.is_empty() {
        return Ok(());
    }
    match db
        .write(
            "pokemon",
            MARK_NOTIFIED_SQL,
            &[
                json!(seller_uid),
                json!(ct_product_ids.to_vec()),
                json!(event_id),
            ],
        )
        .await
    {
        Ok(_) => Ok(()),
        Err(error) if error.is_table_missing() => Ok(()),
        Err(error) => Err(error),
    }
}

/// Stamp `resolved_at` once a decision has been carried out.
pub async fn mark_resolved(db: &DbPools, seller_uid: &str, ct_product_id: &str) -> ApiResult<()> {
    match db
        .write(
            "pokemon",
            MARK_RESOLVED_SQL,
            &[json!(seller_uid), json!(ct_product_id)],
        )
        .await
    {
        Ok(_) => Ok(()),
        Err(error) if error.is_table_missing() => Ok(()),
        Err(error) => Err(error),
    }
}

/// Delete pending rows a complete export no longer contains; the count removed.
pub async fn prune_absent_pending(
    db: &DbPools,
    seller_uid: &str,
    present_ct_ids: &[String],
) -> ApiResult<i64> {
    match db
        .write(
            "pokemon",
            PRUNE_ABSENT_PENDING_SQL,
            &[json!(seller_uid), json!(present_ct_ids.to_vec())],
        )
        .await
    {
        Ok(rows) => Ok(rows.len() as i64),
        Err(error) if error.is_table_missing() => Ok(0),
        Err(error) => Err(error),
    }
}

/// Persist a seller's choice and return the refreshed record (`None` when the
/// table is missing, so the caller can report the decision as not applied).
pub async fn save_decision(
    db: &DbPools,
    seller_uid: &str,
    ct_product_id: &str,
    decision: SyncDecision,
) -> ApiResult<Option<DecisionRecord>> {
    match db
        .write(
            "pokemon",
            SAVE_DECISION_SQL,
            &[
                json!(seller_uid),
                json!(ct_product_id),
                json!(decision.as_str()),
            ],
        )
        .await
    {
        Ok(rows) => Ok(rows.first().map(record_from_row)),
        Err(error) if error.is_table_missing() => Ok(None),
        Err(error) => Err(error),
    }
}

/// The concise assistant text: the ct_only/off_sale split, up to five example
/// card names, and the three choices — plain text, no markdown.
fn prompt_text(candidates: &[PendingPromptCandidate], ct_only: usize, off_sale: usize) -> String {
    let total = candidates.len();
    let noun = if total == 1 { "item" } else { "items" };
    let mut text = format!(
        "{total} CardTrader {noun} need your decision: {ct_only} only on CardTrader, {off_sale} off sale on Pokoin."
    );
    let examples: Vec<&str> = candidates
        .iter()
        .map(|candidate| candidate.card_name.as_str())
        .filter(|name| !name.is_empty())
        .take(5)
        .collect();
    if !examples.is_empty() {
        text.push_str(" Examples: ");
        text.push_str(&examples.join(", "));
        text.push('.');
    }
    text.push_str(
        " Choose to keep each on CardTrader only, import it to Pokoin, or remove it from CardTrader.",
    );
    text
}

/// The `metadata` object: kind, batch id, counts, up to 200 product ids and up
/// to 25 item previews.
fn build_metadata(
    event_id: &str,
    candidates: &[PendingPromptCandidate],
    ct_only: usize,
    off_sale: usize,
) -> Value {
    let product_ids: Vec<Value> = candidates
        .iter()
        .take(200)
        .map(|candidate| json!(candidate.ct_product_id))
        .collect();
    let items: Vec<Value> = candidates
        .iter()
        .take(25)
        .map(|candidate| {
            json!({
                "ctProductId": candidate.ct_product_id,
                "cardId": candidate.card_id,
                "game": candidate.game,
                "cardName": candidate.card_name,
                "setName": candidate.set_name,
                "cardImageUrl": candidate.card_image_url,
                "condition": candidate.condition,
                "language": candidate.language,
                "ctQuantity": candidate.ct_quantity,
                "ctPricePkn": pkn_num(candidate.ct_price_pkn),
                "sealed": candidate.sealed,
                "mismatchKind": candidate.mismatch_kind.as_str(),
            })
        })
        .collect();
    json!({
        "kind": "cardtrader_sync_prompt",
        "batchId": event_id,
        "count": candidates.len(),
        "ctOnlyCount": ct_only,
        "offSaleCount": off_sale,
        "productIds": product_ids,
        "items": items,
    })
}

/// Send ONE batched Poko message: an assistant event under
/// `poko_conversations/{seller_uid}/events/{event_id}` with a genuine Firestore
/// `timestampValue` `createdAt`, plus a conversation summary merge. `event_id`
/// is the batch id, the `turnId` and the `metadata.batchId`.
pub async fn notify_seller_via_poko(
    firestore: &dyn FirestoreStore,
    seller_uid: &str,
    candidates: &[PendingPromptCandidate],
    event_id: &str,
) -> ApiResult<()> {
    if candidates.is_empty() {
        return Ok(());
    }
    let ct_only = candidates
        .iter()
        .filter(|candidate| candidate.mismatch_kind == MismatchKind::CtOnly)
        .count();
    let off_sale = candidates
        .iter()
        .filter(|candidate| candidate.mismatch_kind == MismatchKind::OffSaleOnPokoin)
        .count();
    let count = candidates.len();
    let text = prompt_text(candidates, ct_only, off_sale);
    let cards: Vec<Value> = candidates
        .iter()
        .take(6)
        .map(PendingPromptCandidate::to_card)
        .collect();
    let metadata = build_metadata(event_id, candidates, ct_only, off_sale);

    firestore
        .merge_doc(
            &format!("poko_conversations/{}/events", seller_uid),
            event_id,
            json!({
                "role": "assistant",
                "text": text,
                "cards": cards,
                "images": [],
                "source": "cardtrader_sync_prompt",
                "turnId": event_id,
                "clientTurnId": "",
                "metadata": metadata,
                "createdAt": firestore_now_timestamp(),
            }),
        )
        .await?;

    firestore
        .merge_doc(
            "poko_conversations",
            seller_uid,
            json!({
                "uid": seller_uid,
                "updatedAt": firestore_now_timestamp(),
                "lastPromptEventId": event_id,
                "pendingSyncDecisionsCount": count,
            }),
        )
        .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: &str, name: &str, kind: MismatchKind) -> PendingPromptCandidate {
        PendingPromptCandidate {
            ct_product_id: id.to_string(),
            blueprint_id: "110481".to_string(),
            card_id: "220962".to_string(),
            game: "pokemon".to_string(),
            card_name: name.to_string(),
            set_name: "Set".to_string(),
            card_image_url: "https://img/1.png".to_string(),
            condition: "NM".to_string(),
            language: "EN".to_string(),
            ct_quantity: 2,
            ct_price_pkn: 12.5,
            sealed: false,
            mismatch_kind: kind,
            existing_listing_id: None,
        }
    }

    #[test]
    fn decisions_and_kinds_round_trip_through_their_wire_strings() {
        assert_eq!(SyncDecision::Pending.as_str(), "pending");
        assert_eq!(SyncDecision::ImportToPokoin.as_str(), "import_to_pokoin");
        assert_eq!(SyncDecision::KeepCtOnly.as_str(), "keep_ct_only");
        assert_eq!(SyncDecision::RemoveFromCt.as_str(), "remove_from_ct");
        assert_eq!(
            SyncDecision::parse("import_to_pokoin"),
            Some(SyncDecision::ImportToPokoin)
        );
        assert_eq!(SyncDecision::parse("nope"), None);
        assert_eq!(SyncDecision::from_str_lossy("nope"), SyncDecision::Pending);
        assert_eq!(MismatchKind::CtOnly.as_str(), "ct_only");
        assert_eq!(MismatchKind::OffSaleOnPokoin.as_str(), "off_sale_on_pokoin");
        assert_eq!(
            MismatchKind::parse("off_sale_on_pokoin"),
            Some(MismatchKind::OffSaleOnPokoin)
        );
        // The wire shape of an enum is its `as_str`, not the variant name.
        assert_eq!(
            serde_json::to_value(SyncDecision::KeepCtOnly).unwrap(),
            json!("keep_ct_only")
        );
        assert_eq!(
            serde_json::to_value(MismatchKind::OffSaleOnPokoin).unwrap(),
            json!("off_sale_on_pokoin")
        );
    }

    #[test]
    fn a_row_reads_back_into_a_camel_case_record() {
        let row = json!({
            "ct_product_id": "900001",
            "blueprint_id": "110481",
            "pokoin_card_id": "220962",
            "marketplace_game": "pokemon",
            "card_name": "Espurr",
            "set_name": "Set",
            "card_image_url": "https://img/1.png",
            "condition": "NM",
            "language": "EN",
            "ct_quantity": 3,
            "ct_price_pkn": "12.50",
            "sealed": false,
            "mismatch_kind": "off_sale_on_pokoin",
            "existing_listing_id": "11111111-1111-1111-1111-111111111111",
            "decision": "keep_ct_only",
            "resolved_at": null,
            "notified_event_id": "evt-1",
            "notified_at": "2026-12-22T10:00:00.000Z",
            "decided_at": null,
            "last_seen_at": "2026-12-22T09:00:00.000Z",
        });
        let record = record_from_row(&row);
        assert_eq!(record.ct_product_id, "900001");
        assert_eq!(record.card_id, "220962");
        assert_eq!(record.ct_quantity, 3);
        assert_eq!(record.ct_price_pkn, 12.5);
        assert_eq!(record.mismatch_kind, MismatchKind::OffSaleOnPokoin);
        assert_eq!(record.decision, SyncDecision::KeepCtOnly);
        assert_eq!(
            record.existing_listing_id.as_deref(),
            Some("11111111-1111-1111-1111-111111111111")
        );
        assert_eq!(
            record.notified_at.as_deref(),
            Some("2026-12-22T10:00:00.000Z")
        );
        assert!(record.resolved_at.is_none());
        // camelCase on the wire.
        let value = serde_json::to_value(&record).unwrap();
        assert_eq!(value["ctProductId"], json!("900001"));
        assert_eq!(value["cardId"], json!("220962"));
        assert_eq!(value["mismatchKind"], json!("off_sale_on_pokoin"));
        assert_eq!(value["decision"], json!("keep_ct_only"));
        assert_eq!(
            value["existingListingId"],
            json!("11111111-1111-1111-1111-111111111111")
        );
    }

    #[test]
    fn the_prompt_text_and_metadata_split_the_kinds_and_cap_the_arrays() {
        let many: Vec<PendingPromptCandidate> = (0..30)
            .map(|i| candidate(&format!("p{i}"), &format!("Card {i}"), MismatchKind::CtOnly))
            .collect();
        let mut with_off_sale = many.clone();
        with_off_sale[0].mismatch_kind = MismatchKind::OffSaleOnPokoin;
        let ct_only = with_off_sale
            .iter()
            .filter(|c| c.mismatch_kind == MismatchKind::CtOnly)
            .count();
        let off_sale = with_off_sale.len() - ct_only;
        let text = prompt_text(&with_off_sale, ct_only, off_sale);
        assert!(text.contains("30 CardTrader items"));
        assert!(text.contains(&format!("{ct_only} only on CardTrader")));
        assert!(text.contains(&format!("{off_sale} off sale on Pokoin")));
        // At most five example names (the fixed sentences add two more
        // separators, so count only the Examples section).
        let examples = text
            .split_once("Examples: ")
            .map(|(_, rest)| rest.split('.').next().unwrap_or(""))
            .unwrap_or("");
        assert!(
            examples.matches(", ").count() <= 4,
            "at most five example names: {examples}"
        );

        let metadata = build_metadata("evt-1", &with_off_sale, ct_only, off_sale);
        assert_eq!(metadata["kind"], json!("cardtrader_sync_prompt"));
        assert_eq!(metadata["batchId"], json!("evt-1"));
        assert_eq!(metadata["count"], json!(30));
        assert_eq!(metadata["ctOnlyCount"], json!(ct_only));
        assert_eq!(metadata["offSaleCount"], json!(off_sale));
        assert_eq!(metadata["productIds"].as_array().unwrap().len(), 30);
        assert_eq!(metadata["items"].as_array().unwrap().len(), 25);
        let item = &metadata["items"][0];
        assert_eq!(item["mismatchKind"], json!("off_sale_on_pokoin"));
        assert_eq!(item["ctPricePkn"], json!(12.5));
    }

    #[tokio::test]
    async fn notify_writes_one_assistant_event_with_a_firestore_timestamp() {
        use crate::firebase::MemoryFirestore;
        let store = MemoryFirestore::new();
        let candidates = vec![
            candidate("p1", "Charizard ex", MismatchKind::CtOnly),
            candidate("p2", "Pikachu VMAX", MismatchKind::OffSaleOnPokoin),
        ];
        notify_seller_via_poko(&store, "seller-1", &candidates, "evt-1")
            .await
            .expect("notify");

        let event = store
            .get_doc("poko_conversations/seller-1/events", "evt-1")
            .await
            .expect("get event");
        assert!(event.exists);
        assert_eq!(event.data["role"], json!("assistant"));
        assert_eq!(event.data["source"], json!("cardtrader_sync_prompt"));
        assert_eq!(event.data["turnId"], json!("evt-1"));
        assert_eq!(event.data["clientTurnId"], json!(""));
        // createdAt is the genuine Firestore timestamp sentinel, not an ISO string.
        let created = event.data["createdAt"].clone();
        assert!(created.get("__firestoreTimestamp").is_some());
        assert!(created.get("stringValue").is_none());
        // A six-card preview, here two.
        assert_eq!(event.data["cards"].as_array().unwrap().len(), 2);
        assert_eq!(event.data["cards"][0]["kind"], json!("card"));
        assert_eq!(event.data["images"], json!([]));
        assert_eq!(
            event.data["metadata"]["kind"],
            json!("cardtrader_sync_prompt")
        );
        assert_eq!(event.data["metadata"]["count"], json!(2));

        let conversation = store
            .get_doc("poko_conversations", "seller-1")
            .await
            .expect("get conversation");
        assert!(conversation.exists);
        assert_eq!(conversation.data["uid"], json!("seller-1"));
        assert_eq!(conversation.data["lastPromptEventId"], json!("evt-1"));
        assert_eq!(conversation.data["pendingSyncDecisionsCount"], json!(2));
        assert!(conversation.data["updatedAt"]
            .get("__firestoreTimestamp")
            .is_some());
    }
}
