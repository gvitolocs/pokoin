/**
 * Compare a needed card (and its printings) against the person's owned card counts.
 * Classifies copies into exact printing owned, another printing owned, and missing.
 */

function toCountMap(owned) {
  const out = new Map();
  if (!owned) return out;
  if (owned instanceof Map) {
    for (const [k, v] of owned.entries()) {
      const n = Math.max(0, Math.trunc(Number(v) || 0));
      if (n > 0) out.set(String(k), (out.get(String(k)) || 0) + n);
    }
    return out;
  }
  if (Array.isArray(owned)) {
    for (const entry of owned) {
      const id = entry?.cardId ?? entry?.card_id ?? entry?.id;
      const qty = entry?.count ?? entry?.qty ?? entry?.quantity ?? 1;
      const n = Math.max(0, Math.trunc(Number(qty) || 0));
      if (id != null && n > 0) out.set(String(id), (out.get(String(id)) || 0) + n);
    }
    return out;
  }
  if (typeof owned === 'object') {
    for (const [k, v] of Object.entries(owned)) {
      const n = Math.max(0, Math.trunc(Number(v) || 0));
      if (n > 0) out.set(String(k), n);
    }
  }
  return out;
}

function printingId(printing) {
  if (Array.isArray(printing)) return printing[0] != null ? String(printing[0]) : '';
  if (printing && typeof printing === 'object') {
    const id = printing.cardId ?? printing.card_id ?? printing.id;
    return id != null ? String(id) : '';
  }
  if (printing != null) return String(printing);
  return '';
}

/**
 * Compute ownership for a single card line.
 *
 * @param {object|string} cardOrId - Card object (or target cardId string)
 * @param {Array} printings - Printings array (tuples `[cardId, ...]` or objects `{cardId}` or ids)
 * @param {Map|object|Array} ownedCounts - Owned cardId -> count
 * @param {number} [needQty=1] - Copies needed
 * @returns {{
 *   status: 'owned_exact'|'owned_other'|'partial'|'missing',
 *   needed: number,
 *   exact: number,
 *   other: number,
 *   missing: number,
 *   exactAvailable: number,
 *   otherAvailable: number,
 *   exactCardId: string,
 *   otherCardIds: string[],
 * }}
 */
export function cardOwnership(cardOrId, printings, ownedCounts, needQty = 1) {
  const owned = toCountMap(ownedCounts);
  const need = Math.max(0, Math.trunc(Number(needQty) || 0));
  const exactCardId = typeof cardOrId === 'object' && cardOrId !== null
    ? String(cardOrId.cardId ?? cardOrId.card_id ?? '')
    : String(cardOrId ?? '');
  const list = Array.isArray(printings)
    ? printings
    : (typeof cardOrId === 'object' && Array.isArray(cardOrId?.printings) ? cardOrId.printings : []);

  const exactAvailable = exactCardId ? (owned.get(exactCardId) || 0) : 0;
  let otherAvailable = 0;
  const otherCardIds = [];
  const seen = new Set(exactCardId ? [exactCardId] : []);

  for (const p of list) {
    const id = printingId(p);
    if (!id || seen.has(id)) continue;
    seen.add(id);
    const qty = owned.get(id) || 0;
    if (qty > 0) {
      otherAvailable += qty;
      otherCardIds.push(id);
    }
  }

  const exact = Math.min(need, exactAvailable);
  const remaining = Math.max(0, need - exact);
  const other = Math.min(remaining, otherAvailable);
  const missing = Math.max(0, remaining - other);

  let status = 'missing';
  if (need === 0) {
    status = exactAvailable > 0 ? 'owned_exact' : (otherAvailable > 0 ? 'owned_other' : 'missing');
  } else if (exact >= need) {
    status = 'owned_exact';
  } else if (exact + other >= need) {
    status = 'owned_other';
  } else if (exact + other > 0) {
    status = 'partial';
  }

  return {
    status,
    needed: need,
    exact,
    other,
    missing,
    exactAvailable,
    otherAvailable,
    exactCardId,
    otherCardIds,
  };
}

/**
 * Compute ownership across a full deck. Draws from a shared pool of owned counts
 * so duplicate lines sharing printings never double-count owned copies.
 */
export function deckOwnership(deck, index, ownedCounts, { excludeSections = ['bench'] } = {}) {
  const pool = toCountMap(ownedCounts);
  const skip = new Set((excludeSections || []).map((s) => String(s).toLowerCase()));
  const byKey = index?.byKey instanceof Map ? index.byKey : null;
  const byCardId = index?.byCardId instanceof Map ? index.byCardId : null;

  const lines = [];
  const missingItems = [];
  let needed = 0;
  let exact = 0;
  let other = 0;
  let missing = 0;

  for (const item of Array.isArray(deck?.items) ? deck.items : []) {
    const sec = String(item?.section || 'main').toLowerCase();
    if (skip.has(sec)) continue;
    const qty = Math.max(0, Math.trunc(Number(item?.qty) || 0));
    if (!qty) continue;
    const card = (byKey && byKey.get(item.key))
      || (byCardId && byCardId.get(String(item.cardId)))
      || null;
    const printings = card?.printings || item?.printings || [];
    const targetId = String(item?.cardId ?? card?.cardId ?? '');

    const result = cardOwnership(targetId, printings, pool, qty);
    // Deduct consumed copies from the shared pool.
    if (result.exact > 0 && targetId) {
      pool.set(targetId, Math.max(0, (pool.get(targetId) || 0) - result.exact));
    }
    let toDeduct = result.other;
    for (const oid of result.otherCardIds) {
      if (toDeduct <= 0) break;
      const have = pool.get(oid) || 0;
      const take = Math.min(have, toDeduct);
      pool.set(oid, have - take);
      toDeduct -= take;
    }

    needed += result.needed;
    exact += result.exact;
    other += result.other;
    missing += result.missing;
    lines.push({ item, ...result });
    if (result.missing > 0) {
      missingItems.push({ ...item, qty: result.missing });
    }
  }

  return { needed, exact, other, missing, lines, missingItems };
}
