/**
 * Lightweight live UI state snapshot from the Scan Desk for Poko chat.
 *
 * The backend (`POST /api/poko-chat`) loads the seller's authoritative scan
 * batch and cards directly from Postgres (`scan_batches` + `scan_items` scoped
 * to `claims.uid`). This module only carries ephemeral desktop UI context that
 * Postgres doesn't hold: which batch is open, focused/selected row ids, active
 * intent/view/sort/currency, and live autopricer miss reasons.
 */

const MAX_SELECTED_IDS = 50;
const MAX_PRICING_REASONS = 60;
const MAX_REASON_LEN = 160;

let activeSnapshot = null;

/** True when `pathname` is a Scan Desk route (with or without a game slug prefix). */
export function isScanDeskPath(pathname = '') {
  const bare = String(pathname || '')
    .split(/[?#]/)[0]
    .replace(/\/+$/, '')
    .toLowerCase();
  if (!bare) return false;
  return bare === '/scan'
    || bare === '/inventory/scan'
    || bare === '/dashboard/scan'
    || /^\/[a-z0-9-]+\/(?:scan|inventory\/scan|dashboard\/scan)$/.test(bare);
}

function cleanId(value) {
  return String(value || '').trim().slice(0, 64);
}

/** Sanitize and store the active Scan Desk UI context for Poko. */
export function setScanPokoContext(input) {
  if (!input || typeof input !== 'object') {
    activeSnapshot = null;
    return null;
  }
  const batchId = cleanId(input.batchId);
  if (!batchId) {
    activeSnapshot = null;
    return null;
  }
  const intent = input.intent === 'collection' ? 'collection' : 'list';
  const view = input.view === 'grid' ? 'grid' : 'table';
  const sort = String(input.sort || '').trim().slice(0, 32);
  const currency = String(input.currency || '').trim().toUpperCase().slice(0, 8);
  const focusedItemId = cleanId(input.focusedItemId);

  const selectedItemIds = [];
  const seen = new Set();
  if (Array.isArray(input.selectedItemIds)) {
    for (const raw of input.selectedItemIds) {
      const id = cleanId(raw);
      if (!id || seen.has(id)) continue;
      seen.add(id);
      selectedItemIds.push(id);
      if (selectedItemIds.length >= MAX_SELECTED_IDS) break;
    }
  }

  const pricingReasons = {};
  let reasonCount = 0;
  if (input.pricingReasons && typeof input.pricingReasons === 'object') {
    for (const [rawId, rawReason] of Object.entries(input.pricingReasons)) {
      if (reasonCount >= MAX_PRICING_REASONS) break;
      const id = cleanId(rawId);
      const reason = String(rawReason || '').trim().slice(0, MAX_REASON_LEN);
      if (!id || !reason) continue;
      pricingReasons[id] = reason;
      reasonCount += 1;
    }
  }

  activeSnapshot = {
    batchId,
    intent,
    view,
    sort,
    currency,
    focusedItemId,
    selectedItemIds,
    pricingReasons,
  };
  return activeSnapshot;
}

export function clearScanPokoContext() {
  activeSnapshot = null;
}

export function peekScanPokoContext() {
  if (!activeSnapshot) return null;
  return {
    ...activeSnapshot,
    selectedItemIds: [...activeSnapshot.selectedItemIds],
    pricingReasons: { ...activeSnapshot.pricingReasons },
  };
}
