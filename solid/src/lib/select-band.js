import { createEffect, createSignal, getOwner, runWithOwner, untrack } from 'solid-js';
import { whenIdle } from './idle.js';
import { lazyModule } from './lazy-module.js';

/**
 * App-lifetime card selection: Windows Explorer
 * gestures over card tiles and desk listing rows — Ctrl/Cmd toggles, Shift
 * takes a range, a drag box on empty page background selects what it
 * touches, and dragging a selected tile carries the whole group.
 *
 * This module is the small eager half: the selection signals tiles read and
 * the page-wide card catalog grids register into. The gesture engine
 * (listeners, rubber band, drag piles) is select-band-gestures.js, loaded
 * when the page goes idle or on the first press — whichever comes first.
 */
const [cardSelected, setCardSelectedSignal] = createSignal(new Set());
const [listingSelected, setListingSelectedSignal] = createSignal(new Set());
const [band, setBand] = createSignal(null);

export { band as selectBand, cardSelected, listingSelected, setBand };

/** Synchronous mirrors: gestures read and write these inside one event. */
export const bandState = {
  cards: cardSelected(),
  listings: listingSelected(),
  cardAnchor: '',
  listingAnchor: '',
  catalog: new Map(),
  shop: { offers: [], deskCard: null },
  customTarget: null,
};
const gridCards = new Map();
/** Ref-counted self-registered tiles so any CardTile inside CardSelectGrid is always in the catalog. */
const tileCards = new Map();

function sameSet(a, b) {
  if (a === b) return true;
  if (!a || !b || a.size !== b.size) return false;
  for (const item of a) {
    if (!b.has(item)) return false;
  }
  return true;
}

export function setCards(next) {
  if (sameSet(bandState.cards, next)) return;
  bandState.cards = next;
  setCardSelectedSignal(() => next);
}

export function setListings(next) {
  if (sameSet(bandState.listings, next)) return;
  bandState.listings = next;
  setListingSelectedSignal(() => next);
}

function rebuildCatalog() {
  const next = new Map();
  for (const list of gridCards.values()) {
    for (const card of list || []) {
      const id = String(card?.id || card?.cardId || '');
      if (id) next.set(id, card);
    }
  }
  for (const [id, entry] of tileCards.entries()) {
    if (entry?.card) next.set(id, entry.card);
  }
  const desk = bandState.shop.deskCard;
  if (desk?.id) next.set(String(desk.id), desk);
  bandState.catalog = next;
}

/** O(1) tile registration: keeps catalog live even if a grid omits `cards` or overlays prices. */
export function registerTileCard(id, card) {
  const key = String(id || card?.id || card?.cardId || '');
  if (!key || !card) return;
  const entry = tileCards.get(key);
  if (entry) {
    entry.count += 1;
    entry.card = card;
  } else {
    tileCards.set(key, { card, count: 1 });
  }
  bandState.catalog.set(key, card);
}

export function unregisterTileCard(id) {
  const key = String(id || '');
  if (!key) return;
  const entry = tileCards.get(key);
  if (!entry) return;
  entry.count -= 1;
  if (entry.count > 0) return;
  tileCards.delete(key);
  // Restore from gridCards / deskCard if still present, else remove.
  for (const list of gridCards.values()) {
    for (const card of list || []) {
      if (String(card?.id || card?.cardId || '') === key) {
        bandState.catalog.set(key, card);
        return;
      }
    }
  }
  const desk = bandState.shop.deskCard;
  if (desk?.id && String(desk.id) === key) {
    bandState.catalog.set(key, desk);
    return;
  }
  bandState.catalog.delete(key);
}

export function registerGridCards(key, list) {
  if (!key) return;
  gridCards.set(key, list || []);
  rebuildCatalog();
}

export function unregisterGridCards(key) {
  if (!key) return;
  gridCards.delete(key);
  rebuildCatalog();
}

/** Card desk: its listings and desk card join a mixed drag pile. */
export function registerShop({ offers = [], deskCard = null } = {}) {
  bandState.shop = { offers: offers || [], deskCard: deskCard || null };
  if (deskCard?.id) bandState.catalog.set(String(deskCard.id), deskCard);
  else rebuildCatalog();
}

export function unregisterShop() {
  bandState.shop = { offers: [], deskCard: null };
  rebuildCatalog();
}

/**
 * Register a page-local marquee target (e.g. MyPokoin InventoryBoard or Scan Desk)
 * so rubber-band dragging updates that desk's own selection Set directly.
 */
export function registerBandTarget(target) {
  bandState.customTarget = target || null;
  return () => {
    if (bandState.customTarget === target) bandState.customTarget = null;
  };
}

export const bandEngine = lazyModule(() => import('./select-band-gestures.js'));

/** Ctrl/Cmd/Shift click on a tile, ranged over its grid's ids. */
export function clickCard(id, event, ids = []) {
  const engine = bandEngine.mod();
  if (engine) {
    engine.clickCard(id, event, ids);
    return;
  }
  bandEngine.ensure().then((loaded) => loaded.clickCard(id, event, ids)).catch(() => {});
}

/**
 * The drag payload for a tile: the selected group (or desk mix) when the
 * held tile is part of one, else null — the tile then drags just itself.
 * Nothing can be selected before the engine has loaded.
 */
export function dragPayload(card) {
  return bandEngine.mod()?.dragPayload(card) || null;
}

/** Card desk drag (a held listing or tile): the mixed pile, or null. */
export function deskDragReference(held) {
  return bandEngine.mod()?.dragReference(held) || null;
}

let installed = false;

/**
 * Chrome calls this once from its body (an owner), with an accessor for the
 * route (pathname + search) whose change drops the selection.
 */
export function installSelectBand(route) {
  if (installed || typeof document === 'undefined') return;
  installed = true;
  const owner = getOwner();
  const start = () => bandEngine.ensure()
    .then((engine) => runWithOwner(owner, () => engine.startGestures()))
    .catch(() => {});
  const cancelIdle = whenIdle(start);
  const onFirstPress = () => {
    cancelIdle();
    start();
  };
  document.addEventListener('pointerdown', onFirstPress, { once: true, capture: true });
  // Grids and the desk unregister their own cards when they unmount.
  createEffect(route, () => {
    setCards(new Set());
    setListings(new Set());
    bandState.cardAnchor = '';
    bandState.listingAnchor = '';
    untrack(bandEngine.mod)?.endGesture();
  }, { defer: true });
}
