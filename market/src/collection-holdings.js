/** Pure helpers for Portfolio / Collection owned counts. */

import { isLiveInventoryListing } from './inventory-listings.js';
import { inventoryMarketValue } from './inventory-price.js';

export function sumOwnedQuantity(rows = []) {
  let total = 0;
  for (const row of rows) {
    const qty = Number(row?.quantity);
    total += Number.isFinite(qty) && qty > 0 ? qty : 0;
  }
  return total;
}

export function isNftHolding(row = {}) {
  return row.ownershipType === 'nft'
    || row.fulfillmentMode === 'nft_only'
    || row.nftStatus === 'owned';
}

/**
 * True when a collection row is an active Pokoin Vault (digital/NFT custody)
 * holding with positive quantity that has not been requested for physical shipping.
 */
export function isVaultCustodyHolding(row = {}) {
  if (!isNftHolding(row)) return false;
  const qty = Number(row?.quantity);
  if (!Number.isFinite(qty) || qty <= 0) return false;
  const status = String(row?.physicalShippingStatus || '').trim().toLowerCase();
  return !status || status === 'not_requested';
}

/** Set of card IDs (and blueprint IDs) currently held in the Pokoin Vault. */
export function vaultOwnedCardIds(rows = []) {
  const ids = new Set();
  for (const row of rows || []) {
    if (!isVaultCustodyHolding(row)) continue;
    const cardId = String(row?.cardId || '').trim();
    const blueprintId = String(row?.blueprintId || '').trim();
    if (cardId) ids.add(cardId);
    if (blueprintId) ids.add(blueprintId);
  }
  return ids;
}

export function partitionHoldings(rows = []) {
  const physical = [];
  const nft = [];
  for (const row of rows) {
    if (isNftHolding(row)) nft.push(row);
    else physical.push(row);
  }
  return { physical, nft, ownedCards: sumOwnedQuantity(rows) };
}

function listingIdOf(listing) {
  return String(listing?.id || listing?.listingId || '');
}

function listingSourceId(listing) {
  return String(listing?.sourceListingId || listing?.source_listing_id || '');
}

/**
 * Left side is owned and not for sale. Right side is a live or paused listing.
 * A listed card stays owned only when explicitly linked by listing id or the
 * listing's source id — never by bare cardId, so holding a separate physical
 * copy of a card you also sell never disappears from Collection into Listed.
 */
export function splitOwnedDesk(holdings = [], listings = []) {
  const live = (Array.isArray(listings) ? listings : []).filter(isLiveInventoryListing);
  const liveById = new Map(live.map((row) => [listingIdOf(row), row]));
  const usedListings = new Set();
  const held = [];
  const listed = [];
  const free = [];
  const nfts = [];

  for (const holding of holdings || []) {
    if (isNftHolding(holding)) {
      nfts.push({ kind: 'nft', holding });
      continue;
    }
    const linkedId = String(holding?.listingId || '');
    const linked = linkedId && liveById.get(linkedId);
    if (linked) {
      usedListings.add(listingIdOf(linked));
      listed.push({ kind: 'linked', holding, listing: linked });
      continue;
    }
    free.push(holding);
  }

  for (const listing of live) {
    const id = listingIdOf(listing);
    if (usedListings.has(id)) continue;
    const sourceId = listingSourceId(listing);
    const sourceIndex = sourceId
      ? free.findIndex((holding) => String(holding.id) === sourceId)
      : -1;
    if (sourceIndex >= 0) {
      const [holding] = free.splice(sourceIndex, 1);
      usedListings.add(id);
      listed.push({ kind: 'linked', holding, listing });
      continue;
    }
    listed.push({ kind: 'listing', listing });
  }

  for (const holding of free) held.push({ kind: 'holding', holding });
  held.push(...nfts);
  return { held, listed };
}

/** Name, set, and collector text plus optional condition and language. */
export function collectionRowMatches(row, { query = '', location = '', condition = '', language = '' } = {}) {
  const loc = String(row?.location || row?.storageLocation || row?.storage_location || '').trim();
  const hay = [row?.cardName, row?.name, row?.setName, row?.collectorNumber, row?.cardId, loc]
    .filter(Boolean)
    .join(' ')
    .toLowerCase();
  const fold = (value) => String(value || '').toLowerCase().replace(/[\s·•.,_/\\-]+/g, '');
  const q = String(query || '').trim().toLowerCase();
  if (q && !hay.includes(q) && !(loc && fold(loc).includes(fold(q)))) return false;
  const locQ = String(location || '').trim();
  if (locQ && !loc.toLowerCase().includes(locQ.toLowerCase()) && !fold(loc).includes(fold(locQ))) return false;
  if (condition && String(row?.condition || '').toUpperCase() !== String(condition).toUpperCase()) return false;
  if (language && String(row?.language || '').toUpperCase() !== String(language).toUpperCase()) return false;
  return true;
}

/** Cheapest Pokoin ask, else the sold median, as the collection listing suggestion. */
export function suggestedHoldingAsk(prices, holding) {
  const value = inventoryMarketValue(prices, {
    ...holding,
    cardId: holding?.cardId || holding?.blueprintId,
  }, 'pokoin');
  if (!value?.value) return '';
  return String(Math.round(value.value));
}

/**
 * The seller's own saved trade/asking price on a holding, or null. This is a
 * personal valuation for trades — the row is still not listed for sale.
 */
export function persistedHoldingPricePkn(row) {
  const raw = row?.pricePkn ?? row?.tradeValuePkn;
  if (raw == null || raw === '') return null;
  const value = Number(raw);
  if (!Number.isFinite(value) || value <= 0) return null;
  return value;
}

/** `{ [id]: pkn }` for the rows that carry a saved price: seeds the ask inputs. */
export function initialHoldingAsks(rows = []) {
  const asks = {};
  for (const row of rows || []) {
    const id = String(row?.id || '');
    const pkn = persistedHoldingPricePkn(row);
    if (!id || pkn == null) continue;
    asks[id] = pkn;
  }
  return asks;
}
