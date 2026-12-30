import { isLiveInventoryListing } from './inventory-listings.js';

/**
 * Candidate public/catalog identifiers for one card row on a set, artist, or
 * species desk. Matches the `cardId` / `blueprintId` keys emitted by
 * `GET /api/marketplace-collection-summary?ids=1`.
 */
export function cardOwnershipKeys(card) {
  if (!card || typeof card !== 'object') return [];
  const keys = [];
  for (const raw of [card.id, card.card_id, card.cardId, card.blueprintId, card.blueprint_id]) {
    const id = String(raw ?? '').trim();
    if (id && !keys.includes(id)) keys.push(id);
  }
  return keys;
}

/** True when `card` matches at least one identifier in `idSet`. */
export function isCardOwned(card, idSet) {
  if (!idSet || typeof idSet.has !== 'function' || idSet.size === 0) return false;
  for (const key of cardOwnershipKeys(card)) {
    if (idSet.has(key)) return true;
  }
  return false;
}

/** Extract positive-quantity card IDs from collection holding rows. */
export function collectionOwnedCardIds(rows = []) {
  const ids = new Set();
  for (const row of rows || []) {
    const qty = Number(row?.quantity);
    if (!Number.isFinite(qty) || qty <= 0) continue;
    for (const raw of [row?.cardId, row?.blueprintId, row?.card_id]) {
      const id = String(raw ?? '').trim();
      if (id) ids.add(id);
    }
  }
  return ids;
}

/** Extract live (active/paused, positive quantity) card IDs from seller listings. */
export function listedOwnedCardIds(listings = []) {
  const ids = new Set();
  for (const row of listings || []) {
    if (!isLiveInventoryListing(row)) continue;
    for (const raw of [row?.cardId, row?.card_id, row?.blueprintId]) {
      const id = String(raw ?? '').trim();
      if (id) ids.add(id);
    }
  }
  return ids;
}

/** Merge a collection ID set and a live-listing ID set into one union set. */
export function unionIdSets(collectionIds, listedIds) {
  const owned = new Set();
  if (collectionIds) {
    for (const id of collectionIds) {
      const trimmed = String(id ?? '').trim();
      if (trimmed) owned.add(trimmed);
    }
  }
  if (listedIds) {
    for (const id of listedIds) {
      const trimmed = String(id ?? '').trim();
      if (trimmed) owned.add(trimmed);
    }
  }
  return owned;
}

/**
 * Compute distinct set-completion counts over `cards`.
 *
 * Each card in the set counts at most once toward `total` even when held in both
 * collection and active/paused listings (industry-standard binder completion).
 */
export function computeSetOwnership(cards = [], ownership = {}) {
  const list = Array.isArray(cards) ? cards : [];
  const total = list.length;
  const ownedIds = ownership?.ownedIds instanceof Set ? ownership.ownedIds : new Set();
  const collectionIds = ownership?.collectionIds instanceof Set ? ownership.collectionIds : new Set();
  const listedIds = ownership?.listedIds instanceof Set ? ownership.listedIds : new Set();

  let owned = 0;
  let inCollection = 0;
  let inListings = 0;

  for (const card of list) {
    const keys = cardOwnershipKeys(card);
    if (!keys.length) continue;
    let matchedOwned = false;
    let matchedCollection = false;
    let matchedListed = false;
    for (const key of keys) {
      if (!matchedOwned && ownedIds.has(key)) matchedOwned = true;
      if (!matchedCollection && collectionIds.has(key)) matchedCollection = true;
      if (!matchedListed && listedIds.has(key)) matchedListed = true;
    }
    if (matchedOwned || matchedCollection || matchedListed) owned += 1;
    if (matchedCollection) inCollection += 1;
    if (matchedListed) inListings += 1;
  }

  const percent = total > 0 ? Math.round((owned / total) * 100) : 0;
  return {
    owned,
    total,
    percent,
    complete: total > 0 && owned >= total,
    inCollection,
    inListings,
  };
}
