//! The scan submit ownership writer, on the accounts crate's Firestore client.
//!
//! `pokoin-external` keeps the collection write behind the `ScanOwnership` seam
//! and its own constructors fail closed, because the accounts crate owns
//! `user_card_collections`. This is the implementation that seam asks for: it
//! builds the payload with the same `physical_payload_from_scan_row` the
//! collection routes use, so a scan submit and a collection read can never
//! disagree about what a document means.

use std::future::Future;
use std::pin::Pin;

use pokoin_accounts::domain::collection::{
    physical_payload_from_scan_row, ScanOwnershipPayload, COLLECTION,
};
use pokoin_accounts::error::ApiError as AccountsError;
use pokoin_accounts::Firestore;
use pokoin_external::scan_store::{ScanOwnership, ScanOwnershipArgs};
use pokoin_external::{ApiError, ApiResult};
use serde_json::{json, Value};

pub struct AccountsScanOwnership {
    firestore: Firestore,
}

impl AccountsScanOwnership {
    pub fn new(firestore: Firestore) -> Self {
        Self { firestore }
    }
}

/// Every cause answers the seam's fail-closed shape — 503 + `ownership_write_failed` and a fixed
/// sentence, because the accounts error text can carry internal service details. It is logged, and
/// nothing about the row (uid, document path) is logged with it.
fn ownership_failed(error: AccountsError) -> ApiError {
    tracing::warn!(domain = "external", message = %error.message(), "scan ownership write failed");
    ApiError::new(
        503,
        "Collection ownership write is unavailable. Your batch is still open; please try again.",
    )
    .with_code("ownership_write_failed")
}

/// The document and payload one scan row owns. `existing` only decides whether
/// the write restamps `createdAt`: the quantity stays the row's absolute one, so
/// a retry of a submitted batch cannot double-count a copy.
///
/// The error is boxed because an unboxed `AccountsError` makes this signature
/// result large enough for clippy's `result_large_err`; every call site unboxes it.
fn scan_write_plan(
    args: &ScanOwnershipArgs,
    existing: bool,
) -> std::result::Result<ScanOwnershipPayload, Box<AccountsError>> {
    let row = args
        .row
        .as_object()
        .ok_or_else(|| AccountsError::internal("Scan row is not an object."))?;
    physical_payload_from_scan_row(
        &args.uid,
        row,
        &args.batch_id,
        args.listing_id.as_deref(),
        existing,
    )
    .map_err(Box::new)
}

impl ScanOwnership for AccountsScanOwnership {
    // `futures_util::future::BoxFuture`, spelled out: apps/api has no futures dependency.
    fn upsert<'a>(
        &'a self,
        args: ScanOwnershipArgs,
    ) -> Pin<Box<dyn Future<Output = ApiResult<Value>> + Send + 'a>> {
        Box::pin(async move {
            // The document id does not depend on `existing`, so the first plan
            // already names the document to read.
            let planned =
                scan_write_plan(&args, false).map_err(|error| ownership_failed(*error))?;
            let reference = self
                .firestore
                .doc(format!("{COLLECTION}/{}", planned.doc_id));
            let existing = reference.get().await.map_err(ownership_failed)?.is_some();
            let payload = if existing {
                scan_write_plan(&args, true).map_err(|error| ownership_failed(*error))?
            } else {
                planned
            };
            let ScanOwnershipPayload {
                doc_id,
                data,
                quantity,
            } = payload;
            reference.set(data, true).await.map_err(ownership_failed)?;
            Ok(json!({ "docId": doc_id, "quantity": quantity }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pokoin_accounts::firestore::{FieldValue, Value as FirestoreValue};

    fn row_args() -> ScanOwnershipArgs {
        ScanOwnershipArgs {
            uid: "u1".to_string(),
            row: json!({
                "id": "item-9",
                "card_id": "12345",
                "quantity": 3,
                "condition": "LP",
                "language": "JP",
                "foil_state": "reverse",
                "card_name": "Charizard",
                "set_name": "Base Set",
                "collector_number": "4/102"
            }),
            batch_id: "batch-1".to_string(),
            listing_id: Some("listing-9".to_string()),
        }
    }

    #[test]
    fn a_first_write_creates_the_scan_document_with_the_row_quantity() {
        let plan = scan_write_plan(&row_args(), false).expect("plan");
        assert_eq!(plan.doc_id, "scan:item-9");
        assert_eq!(plan.quantity, 3);
        assert_eq!(
            plan.data.fields.get("quantity"),
            Some(&FieldValue::Value(FirestoreValue::Integer(3)))
        );
        assert_eq!(
            plan.data.fields.get("sourceListingId"),
            Some(&FieldValue::Value(FirestoreValue::String(
                "scan:item-9".into()
            )))
        );
        assert!(plan.data.fields.contains_key("createdAt"));
    }

    #[test]
    fn a_repeat_write_for_the_same_row_keeps_the_existing_document_rule() {
        let plan = scan_write_plan(&row_args(), true).expect("plan");
        assert_eq!(
            plan.doc_id, "scan:item-9",
            "the same row names the same document"
        );
        assert_eq!(plan.quantity, 3);
        assert_eq!(
            plan.data.fields.get("quantity"),
            Some(&FieldValue::Value(FirestoreValue::Integer(3))),
            "absolute, so a repeat cannot add a copy"
        );
        assert!(
            !plan.data.fields.contains_key("createdAt"),
            "a repeat must not restamp the creation"
        );
    }

    #[test]
    fn a_row_without_an_id_answers_the_seam_error_shape() {
        let mut args = row_args();
        args.row = json!({ "card_id": "12345", "quantity": 1 });
        let Err(cause) = scan_write_plan(&args, false) else {
            panic!("no item id must fail")
        };
        let error = ownership_failed(*cause);
        assert_eq!(
            (error.status, error.code.as_deref()),
            (503, Some("ownership_write_failed"))
        );
    }
}
