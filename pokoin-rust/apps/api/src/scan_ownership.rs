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

    fn upsert_batch<'a>(
        &'a self,
        items: Vec<ScanOwnershipArgs>,
    ) -> Pin<Box<dyn Future<Output = ApiResult<usize>> + Send + 'a>> {
        Box::pin(async move {
            if items.is_empty() {
                return Ok(0);
            }
            // Plan all doc refs first so we can check existence in 1 batched `get_all`
            // and commit writes in 1-2 batched `commit_batch` calls instead of 2*N HTTP calls.
            let mut planned_list = Vec::with_capacity(items.len());
            let mut refs = Vec::with_capacity(items.len());
            for item in &items {
                let planned =
                    scan_write_plan(item, false).map_err(|error| ownership_failed(*error))?;
                refs.push(
                    self.firestore
                        .doc(format!("{COLLECTION}/{}", planned.doc_id)),
                );
                planned_list.push(planned);
            }
            let mut existing_flags = Vec::with_capacity(refs.len());
            for chunk in refs.chunks(200) {
                let docs = self
                    .firestore
                    .get_all(chunk)
                    .await
                    .map_err(ownership_failed)?;
                existing_flags.extend(docs.into_iter().map(|d| d.is_some()));
            }
            let mut writes: Vec<Value> = Vec::with_capacity(items.len() * 2);
            for ((item, planned), (reference, existing)) in items
                .iter()
                .zip(planned_list)
                .zip(refs.into_iter().zip(existing_flags))
            {
                let payload = if existing {
                    scan_write_plan(item, true).map_err(|error| ownership_failed(*error))?
                } else {
                    planned
                };
                let doc_writes = reference
                    .set_writes(&payload.data, true)
                    .map_err(ownership_failed)?;
                writes.extend(doc_writes);
                // Firestore commit limit is 500 writes; flush cleanly every <=400 writes.
                if writes.len() >= 400 {
                    let batch = std::mem::take(&mut writes);
                    self.firestore
                        .commit_batch(batch)
                        .await
                        .map_err(ownership_failed)?;
                }
            }
            if !writes.is_empty() {
                self.firestore
                    .commit_batch(writes)
                    .await
                    .map_err(ownership_failed)?;
            }
            Ok(items.len())
        })
    }
}
