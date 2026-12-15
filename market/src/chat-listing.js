import { game, knownGameId } from './game.js';
import { displayName, printingIdentity } from './identity.js';
import {
  catalogImageId,
  homepageDerivativeUrl,
  ownCatalogImage,
  preferFullImage,
} from './image-urls.js';
import { leftoverCdnId } from './card-stub.js';
import { sellerHandle } from './listing-meta.js';
import { tilePricePkn } from './pkn.js';

export const LISTING_DRAG_TYPE = 'application/x-pokoin-listing';

const CHAT_HANDLE = /^[a-z0-9]{3,32}$/;
const USER_ID = /^[A-Za-z0-9]{8,128}$/;

export function chatHandle(value) {
  const handle = String(value || '').trim().toLowerCase();
  return CHAT_HANDLE.test(handle) ? handle : '';
}

export function sellerUserId(value) {
  const uid = String(value || '').trim();
  return USER_ID.test(uid) ? uid : '';
}

function cardImage(card, offer) {
  const raw = String(
    offer?.cardImageUrl
    || offer?.imageUrl
    || card?.heroImageUrl
    || card?.imageUrl
    || card?.cdn_image_url
    || card?.image_url
    || card?.gridImageUrl
    || card?.tileImageUrl
    || card?.homepageImageUrl
    || '',
  ).trim();
  // Prefer offer identity when card is missing (listing-only drag).
  const identity = card || {
    id: offer?.cardId || offer?.card_id,
    name: offer?.cardName || offer?.card_name || offer?.name,
    canonicalPath: offer?.canonicalPath || offer?.canonical_path,
  };
  // Drop CardTrader preview_ / foreign hosts; keep leftover ct_id (Eevee 813554).
  const owned = ownCatalogImage(identity, preferFullImage(raw) || raw);
  // Prefer the homepage derivative — same bitmap rails/tiles already painted.
  return homepageDerivativeUrl(owned) || owned || '';
}

function offerCopies(offer) {
  const n = Math.trunc(Number(offer?.quantityAvailable ?? offer?.quantity_available));
  if (!Number.isFinite(n) || n < 1) return null;
  return Math.min(99, n);
}

export function listingReference({ offer, card, qty } = {}) {
  const stock = offerCopies(offer);
  const cardId = String(card?.id || offer?.cardId || offer?.card_id || '');
  const copies = qty != null
    ? listingQty(qty, stock ?? 99)
    : (offer?.qty != null ? listingQty(offer.qty, stock ?? 99) : null);
  return {
    kind: 'listing',
    listingId: String(offer?.id || ''),
    cardId,
    sellerUid: sellerUserId(offer?.sellerUid || offer?.seller_uid),
    seller: chatHandle(sellerHandle(offer)),
    sellerName: String(offer?.sellerName || offer?.sellerDisplayName || '').trim(),
    sellerCountry: String(offer?.sellerCountry || offer?.seller_country || '').trim(),
    cardName: card?.name || offer?.cardName || offer?.name || 'Card',
    setName: String(offer?.setName || offer?.set_name || card?.set || ''),
    number: String(offer?.cardNumber || offer?.card_number || card?.number || ''),
    condition: String(offer?.condition || 'NM'),
    language: String(offer?.language || ''),
    reverse: Boolean(offer?.reverse),
    firstEdition: Boolean(offer?.firstEdition || offer?.first_edition),
    graded: Boolean(offer?.graded),
    grade: String(offer?.grade || offer?.grader || ''),
    imageUrl: cardImage(card, offer),
    path: card?.canonicalPath || offer?.canonicalPath || offer?.canonical_path || '',
    game: knownGameId(card?.game || offer?.game) || game().id,
    pricePkn: Number(offer?.pricePkn) || 0,
    ...(stock != null ? { stock } : {}),
    ...(copies != null ? { qty: copies } : {}),
  };
}

export function cardReference(card) {
  const identity = printingIdentity(card || {});
  return {
    kind: 'card',
    listingId: '',
    cardId: String(card?.id || card?.cardId || ''),
    sellerUid: '',
    seller: '',
    cardName: displayName(card) || card?.name || card?.cardName || 'Card',
    setName: identity.set || String(card?.set || card?.set_name || ''),
    number: identity.number || '',
    rarity: identity.rarity || '',
    artist: identity.artist || '',
    imageUrl: cardImage(card),
    path: card?.canonicalPath || card?.path || '',
    game: knownGameId(card?.game) || game().id,
    pricePkn: Number(tilePricePkn(card) || card?.pricePkn) || 0,
  };
}

/** One drag for a Windows multi-select. Pass the held card first; a single card is still a pile of one in the ghost. */
export function cardsReference(cards) {
  const list = (cards || []).filter((card) => card?.id || card?.cardId).slice(0, 80);
  if (list.length === 1) return cardReference(list[0]);
  if (!list.length) return null;
  const first = cardReference(list[0]);
  return {
    kind: 'cards',
    listingId: '',
    cardId: first.cardId,
    sellerUid: '',
    seller: '',
    cardName: `${list.length} cards`,
    setName: '',
    imageUrl: first.imageUrl,
    path: '',
    game: first.game,
    pricePkn: 0,
    cards: list.map((card) => cardReference(card)),
  };
}

/** One drag for several shop listings (same or different sellers). Held first. */
export function listingsReference(rows) {
  const list = (rows || []).filter((row) => row?.cardName || row?.listingId).slice(0, 80);
  if (list.length === 1) return list[0];
  if (!list.length) return null;
  return {
    kind: 'cards',
    listingId: '',
    cardId: list[0].cardId || '',
    sellerUid: '',
    seller: '',
    cardName: `${list.length} cards`,
    setName: '',
    imageUrl: list[0].imageUrl || '',
    path: '',
    game: knownGameId(list[0].game) || game().id,
    pricePkn: 0,
    cards: list,
  };
}

/** Unique drag rows for drop targets (chat / cart / Desktop). Qty stays on each row. */
export function dragCardsOf(reference) {
  if (!reference) return [];
  if (reference.kind === 'cards' && Array.isArray(reference.cards)) {
    return reference.cards.filter((row) => row?.cardName);
  }
  return [reference];
}

/** Ghost pile layers: listing qty 2 → two scans of the same card (cap 8). */
export function dragGhostOf(reference) {
  const out = [];
  for (const row of dragCardsOf(reference)) {
    const n = Math.min(8, Math.max(1, chatQty(row?.qty)));
    for (let i = 0; i < n; i += 1) out.push(row);
  }
  return out;
}

export function tagKey(row) {
  return `${row?.kind || 'listing'}:${row?.listingId || row?.cardId || row?.cardName || ''}`;
}

/** 1–99, never past the copies this listing still has. */
export function listingQty(value, stock = 99) {
  const rawCap = Math.trunc(Number(stock));
  const cap = Number.isFinite(rawCap) && rawCap >= 1 ? Math.min(99, rawCap) : 99;
  const n = Math.trunc(Number(value));
  const qty = Number.isFinite(n) && n >= 1 ? n : 1;
  return Math.min(cap, qty);
}

/** Quantity the stepper can show, including a count past the seller's copies. */
export function chatQty(value) {
  const n = Math.trunc(Number(value));
  if (!Number.isFinite(n) || n < 1) return 1;
  return Math.min(99, n);
}

/** Copies this listing actually has. Missing stock stays unknown. */
export function explicitStock(value) {
  if (value == null || value === '') return null;
  const n = Math.trunc(Number(value));
  if (!Number.isFinite(n) || n < 1) return null;
  return Math.min(99, n);
}

export function overListingStock(qty, stock) {
  const cap = explicitStock(stock);
  return cap != null && chatQty(qty) > cap;
}

/** Copies the people actually list, preferring one listing id. */
export function listedCopies(listings, people = [], listingId = '') {
  const id = String(listingId || '');
  let best = null;
  for (const offer of listings || []) {
    const copies = offerCopies(offer);
    if (copies == null) continue;
    if (id && String(offer?.id || offer?.listingId || '') === id) return copies;
    if ((people || []).some((person) => samePerson(offer, person))) {
      best = best == null ? copies : Math.max(best, copies);
    }
  }
  return best;
}

export function listingStock(value) {
  const n = Math.trunc(Number(value));
  if (!Number.isFinite(n) || n < 1) return 99;
  return Math.min(99, n);
}

/** A shop listing belongs to a seller. A homepage card does not. */
export function isSellerCard(row) {
  return Boolean(sellerUserId(row?.sellerUid) || chatHandle(row?.seller));
}

export function cardIdOf(row) {
  const id = String(row?.cardId || row?.id || '').trim();
  if (/^\d+$/.test(id)) return id;
  const path = String(row?.path || row?.canonicalPath || '');
  const match = path.match(/\/cards\/(\d+)/);
  return match ? match[1] : '';
}

function samePerson(offer, person) {
  if (!person) return false;
  const uid = sellerUserId(person.uid);
  const handle = chatHandle(person.username);
  const offerUid = sellerUserId(offer?.sellerUid || offer?.seller_uid);
  const offerHandle = chatHandle(sellerHandle(offer) || offer?.seller);
  return Boolean((uid && offerUid === uid) || (handle && offerHandle === handle));
}

/** True when one of these people has this card listed. */
export function personListsCard(listings, people = []) {
  return (listings || []).some((offer) => (people || []).some((person) => samePerson(offer, person)));
}

const OWNED_KEY = 'pokoin.chatOwned';

function personKeys(people) {
  const keys = [];
  for (const person of people || []) {
    const uid = sellerUserId(person?.uid);
    const handle = chatHandle(person?.username);
    if (uid) keys.push(`uid:${uid}`);
    if (handle) keys.push(`name:${handle}`);
  }
  return keys;
}

function readOwnedStore() {
  try {
    const data = JSON.parse(localStorage.getItem(OWNED_KEY) || '{}');
    return data && typeof data === 'object' ? data : {};
  } catch (_) {
    return {};
  }
}

/** 'yes' or 'no' when this browser already learned whether these people list the card. */
export function readCardOwned(cardId, people) {
  const id = String(cardId || '').trim();
  if (!id) return '';
  const data = readOwnedStore();
  for (const key of personKeys(people)) {
    const value = data?.[key]?.[id];
    if (value === 'yes' || value === 'no') return value;
  }
  return '';
}

export function writeCardOwned(cardId, people, owned) {
  const id = String(cardId || '').trim();
  if (!id || (owned !== 'yes' && owned !== 'no')) return;
  const data = readOwnedStore();
  for (const key of personKeys(people)) {
    const bucket = data[key] && typeof data[key] === 'object' ? data[key] : {};
    bucket[id] = owned;
    const cards = Object.keys(bucket);
    if (cards.length > 60) {
      for (const extra of cards.slice(0, cards.length - 60)) delete bucket[extra];
    }
    data[key] = bucket;
  }
  const keys = Object.keys(data);
  if (keys.length > 40) {
    for (const extra of keys.slice(0, keys.length - 40)) delete data[extra];
  }
  try {
    localStorage.setItem(OWNED_KEY, JSON.stringify(data));
  } catch (_) {
    /* private mode */
  }
}

/** Color only a real listing, or a trade card this browser already saw them list. */
export function paintOwned(row, cardId, people) {
  if (isSellerCard(row)) return 'yes';
  if (!cardId) return 'no';
  return readCardOwned(cardId, people) || 'no';
}

/**
 * Dragging the catalog scan has no seller. If the open chat's person
 * lists this printing, attach that listing so it stays in color.
 */
export function referenceForPeer(card, offers, peer = {}) {
  const match = (offers || []).find((offer) => samePerson(offer, peer));
  if (match) return listingReference({ offer: match, card });
  return cardReference(card);
}

export function appendChatTag(tags, reference) {
  if (!reference?.cardName) return tags;
  const key = tagKey(reference);
  const stock = explicitStock(reference.stock);
  const qty = stock != null ? Math.min(stock, chatQty(reference.qty)) : chatQty(reference.qty);
  const next = { ...reference, qty };
  if (stock != null) next.stock = stock;
  else delete next.stock;
  const at = (tags || []).findIndex((row) => tagKey(row) === key);
  if (at >= 0) {
    const copy = tags.slice();
    const prior = explicitStock(copy[at].stock);
    const merged = stock != null && prior != null ? Math.max(prior, stock) : (stock ?? prior);
    copy[at] = { ...copy[at], ...next, qty };
    if (merged != null) copy[at].stock = merged;
    else delete copy[at].stock;
    return copy;
  }
  return [...(tags || []), next].slice(-4);
}

export function catalogPath(href, cardId) {
  const text = String(href || '').trim();
  if (text.startsWith('/marketplace/')) return text.split(/[?#]/)[0];
  try {
    const url = new URL(text, 'https://pokoin.com');
    if (url.pathname.startsWith('/marketplace/')) return url.pathname;
  } catch (_) {
    /* not a URL */
  }
  const id = String(cardId || '').trim();
  return id ? `/marketplace/en/cards/${id}` : '';
}

/** A dashboard miniature or any picture that is not a full catalog card. */
export function looseCardReference({
  imageUrl = '', name = 'Card', href = '', cardId = '', sellerUid = '', seller = '', pricePkn = 0, listingId = '', game: gameId = '',
} = {}) {
  return {
    kind: sellerUserId(sellerUid) ? 'listing' : 'card',
    listingId: String(listingId || ''),
    cardId: String(cardId || ''),
    sellerUid: sellerUserId(sellerUid),
    seller: chatHandle(seller),
    cardName: String(name || 'Card').trim() || 'Card',
    setName: '',
    imageUrl: String(imageUrl || '').trim(),
    path: catalogPath(href, cardId),
    game: knownGameId(gameId) || game().id,
    pricePkn: Number(pricePkn) || 0,
  };
}

/**
 * Catalog a chat tag should load. The row's game wins, then a Poko-thread
 * default (old replies are Pokémon), then the open page.
 */
export function resolveTagGame(row, { defaultGame = '', pageGame } = {}) {
  const explicit = knownGameId(row?.game);
  if (explicit) return explicit;
  const fallback = knownGameId(defaultGame);
  if (fallback) return fallback;
  if (pageGame != null && String(pageGame).trim() !== '') {
    return knownGameId(pageGame) || game().id;
  }
  return game().id;
}

/** Full scan first, so the chat card shows the whole printing. */
export function chatImageSources(row) {
  const stored = String(row?.imageUrl || '').trim();
  const out = [];
  const push = (url) => {
    const value = String(url || '').trim();
    if (value && !out.includes(value)) out.push(value);
  };
  if (!stored) return out;
  push(preferFullImage(stored));
  push(stored);
  push(homepageDerivativeUrl(stored));
  return out;
}

/** Match `_homepage.webp` natural size (~240×335) so drag CSS matches the warm tile. */
export const CARD_DRAG_WIDTH = 240;
export const CARD_DRAG_HEIGHT = 335;

function dragPixelRatio() {
  if (typeof window === 'undefined') return 1;
  const dpr = Number(window.devicePixelRatio) || 1;
  return Math.min(Math.max(dpr, 1), 2);
}

/**
 * Native setDragImage ghost only — still DPR-sized. The visible pile must NOT
 * go through this path: drawImage-scaling the homepage webp into a new buffer
 * is what made the drag look softer than the tile (and black when paint failed).
 */
function sizeDragCanvas(canvas, cssW, cssH) {
  const dpr = dragPixelRatio();
  canvas.width = Math.round(cssW * dpr);
  canvas.height = Math.round(cssH * dpr);
  if (canvas.style) {
    canvas.style.width = `${cssW}px`;
    canvas.style.height = `${cssH}px`;
  }
  const ctx = canvas.getContext?.('2d');
  if (ctx?.setTransform) {
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  }
  if (ctx) {
    ctx.imageSmoothingEnabled = true;
    if ('imageSmoothingQuality' in ctx) {
      ctx.imageSmoothingQuality = 'high';
    }
  }
  return ctx || null;
}

function dragLayerStyle(zIndex, fit = 'cover') {
  return [
    'position:fixed',
    'top:0',
    'left:0',
    `width:${CARD_DRAG_WIDTH}px`,
    `height:${CARD_DRAG_HEIGHT}px`,
    'border-radius:10px',
    'background:#07060b',
    'box-shadow:0 14px 32px rgb(0 0 0 / 0.5)',
    `z-index:${zIndex}`,
    `object-fit:${fit}`,
    'object-position:center',
    'pointer-events:none',
    'display:block',
  ].join(';');
}

let dragGhost;

function dragSourceImage(event) {
  const node = event?.currentTarget;
  if (!node || node.nodeType !== 1) return null;
  if (node.tagName === 'IMG' && !isShopFlagImage(node)) return node;
  const nested = node.querySelector?.(
    [
      '.shop-art img',
      '.shop-card img',
      '.art-cut img',
      '.tile-art img',
      '.seller-listing-art img',
      '.c-art img',
      '.bag-art img',
      '.seller-mover img',
      '.art-frame img',
      '.cart-drop-card img',
      '.desktop-drop-card img',
      '.set-guide-logo img',
      '.set-wordmark',
      '.set-sym',
      '.page-title img',
    ].join(', '),
  );
  if (nested && !isShopFlagImage(nested)) return nested;
  // Stock-quote tiles put <a class="tile-link"> as a sibling of <CardArt> inside .tile-art.
  if (node.matches?.('.tile-link')) {
    const sibling = node.closest?.('.tile-art, .tile')?.querySelector?.('img:not(.art-figure-layer)');
    if (sibling && !isShopFlagImage(sibling)) return sibling;
  }
  // The desk hero is the frame itself, so `.art-frame img` does not match a descendant.
  if (node.matches?.('.art-frame')) return node.querySelector?.('img') || null;
  return null;
}

function isShopFlagImage(img) {
  if (!img) return false;
  if (img.classList?.contains?.('shop-flag')) return true;
  return Boolean(img.closest?.('.shop-flag, .shop-seller, .shop-facets'));
}

function markCardDragging() {
  const root = typeof document !== 'undefined' ? document.documentElement : null;
  if (!root?.classList) return;
  root.classList.add('is-card-dragging');
  // Desk title/set/artist call stopPropagation so window dragstart never
  // fires — notify Chrome directly so Cart/Desktop still mount.
  try {
    window.dispatchEvent(new CustomEvent('pokoin-card-drag'));
  } catch (_) {
    /* jsdom */
  }
  window.addEventListener('dragend', () => {
    root.classList.remove('is-card-dragging');
  }, { once: true, capture: true });
}

const readyImages = new Map();

function rememberWarmImage(img) {
  if (!img || !img.complete || !(img.naturalWidth > 0)) return null;
  for (const key of [img.currentSrc, img.src, img.getAttribute?.('src')]) {
    const src = String(key || '').trim();
    if (!src || src.startsWith('data:')) continue;
    readyImages.set(src, img);
    const path = stripOrigin(src);
    if (path) readyImages.set(path, img);
    const home = homepageDerivativeUrl(src);
    if (home) {
      readyImages.set(home, img);
      readyImages.set(stripOrigin(home), img);
    }
    const fileId = catalogImageId(src);
    if (fileId) readyImages.set(`id:${fileId}`, img);
  }
  return img;
}

/** Decode a wordmark or artist cover before the drag, so a text link can still show it. */
export function preloadDragImage(url) {
  const src = String(url || '').trim();
  if (!src || readyImages.has(src) || typeof Image === 'undefined') return;
  const img = new Image();
  img.decoding = 'async';
  img.src = src;
  rememberWarmImage(img);
}

function readyDragImage(url) {
  const src = String(url || '').trim();
  if (!src) return null;
  for (const key of [src, stripOrigin(src), homepageDerivativeUrl(src), stripOrigin(homepageDerivativeUrl(src))]) {
    if (!key) continue;
    const img = readyImages.get(key);
    if (img?.complete && img.naturalWidth) return img;
  }
  const fileId = catalogImageId(src);
  if (fileId) {
    const byId = readyImages.get(`id:${fileId}`);
    if (byId?.complete && byId.naturalWidth) return byId;
  }
  return null;
}

function stripOrigin(url) {
  return String(url || '').replace(/^https?:\/\/[^/]+/i, '');
}

function urlsLookSame(a, ...candidates) {
  const left = stripOrigin(a);
  if (!left) return false;
  const leftHome = homepageDerivativeUrl(left) || left;
  for (const raw of candidates) {
    const right = stripOrigin(raw);
    if (!right) continue;
    if (left === right || left.endsWith(right) || right.endsWith(left)) return true;
    const rightHome = homepageDerivativeUrl(right) || right;
    if (leftHome && rightHome && (leftHome === rightHome || leftHome.endsWith(rightHome) || rightHome.endsWith(leftHome))) {
      return true;
    }
  }
  return false;
}

function findWarmDocumentImage(url) {
  const src = String(url || '').trim();
  if (!src || typeof document === 'undefined') return null;
  const ready = readyDragImage(src);
  if (ready) return ready;
  const home = homepageDerivativeUrl(src);
  if (home && home !== src) {
    const homeReady = readyDragImage(home);
    if (homeReady) return homeReady;
  }
  const wantId = catalogImageId(src) || catalogImageId(home);
  const wantPath = stripOrigin(home || src);
  for (const img of document.images || []) {
    if (!img?.complete || !(img.naturalWidth > 0)) continue;
    if (img.classList?.contains?.('art-figure-layer')) continue;
    const cur = String(img.currentSrc || img.src || '');
    if (!cur) continue;
    const curPath = stripOrigin(cur);
    if (cur === src || curPath === wantPath || cur.endsWith(src) || (wantPath && curPath.endsWith(wantPath))) {
      return rememberWarmImage(img);
    }
    if (home) {
      const curHome = homepageDerivativeUrl(cur);
      if (curHome && (curHome === home || stripOrigin(curHome) === stripOrigin(home))) {
        return rememberWarmImage(img);
      }
    }
    if (wantId && catalogImageId(cur) === wantId) {
      return rememberWarmImage(img);
    }
  }
  return null;
}

/** Prefer the on-page tile that already painted this card's homepage preview. */
function findWarmRowImage(row, source = null) {
  if (!row) return null;
  if (source && urlsLookSame(
    String(source.currentSrc || source.src || ''),
    row.imageUrl,
    homepageDerivativeUrl(row.imageUrl),
  )) {
    return source;
  }
  if (typeof document !== 'undefined') {
    const cardId = String(row.cardId || '').trim();
    if (cardId && typeof CSS !== 'undefined' && CSS.escape) {
      const tile = document.querySelector(`[data-card-id="${CSS.escape(cardId)}"]`);
      const img = tile?.querySelector?.(
        '.tile-art img:not(.art-figure-layer), .shop-card img, .c-art img, img:not(.art-figure-layer)',
      );
      if (img?.complete && img.naturalWidth > 0) {
        return rememberWarmImage(img);
      }
    }
    const listingId = String(row.listingId || '').trim();
    if (listingId && !listingId.startsWith('bundle:') && typeof CSS !== 'undefined' && CSS.escape) {
      const shop = document.querySelector(`[data-listing-id="${CSS.escape(listingId)}"]`);
      // Never bare `img` — country/language flags come first in the shop row.
      const img = shop?.querySelector?.(
        '.shop-art img, .shop-card img, .art-cut img, .shop-photo img',
      );
      if (img?.complete && img.naturalWidth > 0 && !isShopFlagImage(img)) {
        return rememberWarmImage(img);
      }
    }
    // Desk hero for the same printing when the shop row has no thumbnail.
    if (cardId) {
      const desk = document.querySelector('.art-frame img, .art-frame canvas');
      if (desk?.complete && desk.naturalWidth > 0) {
        const pageId = String(
          document.querySelector('[data-card-id]')?.getAttribute?.('data-card-id')
          || location.pathname.match(/\/cards\/(\d+)/)?.[1]
          || '',
        );
        if (!pageId || pageId === cardId) return rememberWarmImage(desk);
      }
    }
    // Public card_id → leftover ct_id filename prefix used on CDN.
    const leftover = leftoverCdnId(cardId);
    if (leftover) {
      const byId = readyImages.get(`id:${leftover}`);
      if (byId?.complete && byId.naturalWidth) return byId;
      for (const img of document.images || []) {
        if (!img?.complete || !(img.naturalWidth > 0)) continue;
        if (img.classList?.contains?.('art-figure-layer')) continue;
        if (catalogImageId(img.currentSrc || img.src) === leftover) {
          return rememberWarmImage(img);
        }
      }
    }
  }
  const homepage = homepageDerivativeUrl(row.imageUrl) || row.imageUrl;
  return findWarmDocumentImage(homepage)
    || findWarmDocumentImage(row.imageUrl)
    || readyDragImage(homepage)
    || readyDragImage(row.imageUrl);
}

/**
 * Visible pile layer from an already-decoded homepage bitmap.
 * Lossy path we avoid: drawImage-scale into a DPR canvas (soft + easy to leave
 * a black plate on paint errors). Instead copy pixels 1:1 into a canvas the
 * same natural size as the warm img; CSS object-fit sizes the layer — same
 * composite path as the tile's <img>.
 */
function stackLayerFromWarm(warm, zIndex, fit = 'cover') {
  const style = dragLayerStyle(zIndex, fit);
  if (warm?.naturalWidth > 0 && warm?.naturalHeight > 0) {
    const canvas = document.createElement('canvas');
    canvas.className = 'drag-stack-card';
    canvas.setAttribute('aria-hidden', 'true');
    // Exact pixel copy — no resample. naturalWidth×naturalHeight is the
    // homepage webp (~240×335), identical to what the rail already decoded.
    canvas.width = warm.naturalWidth;
    canvas.height = warm.naturalHeight;
    canvas.style.cssText = style;
    const ctx = canvas.getContext('2d');
    if (ctx) {
      try {
        ctx.drawImage(warm, 0, 0, warm.naturalWidth, warm.naturalHeight);
      } catch (_) {
        /* leave dark plate background from CSS */
      }
    }
    return canvas;
  }
  const plate = document.createElement('canvas');
  plate.className = 'drag-stack-card';
  plate.setAttribute('aria-hidden', 'true');
  plate.width = CARD_DRAG_WIDTH;
  plate.height = CARD_DRAG_HEIGHT;
  plate.style.cssText = style;
  const ctx = plate.getContext('2d');
  if (ctx) {
    ctx.fillStyle = '#07060b';
    ctx.fillRect(0, 0, CARD_DRAG_WIDTH, CARD_DRAG_HEIGHT);
  }
  return plate;
}

export function bundleReference({ kind, slug, name, imageUrl, path, game: gameId }) {
  const cleanKind = kind === 'artist' || kind === 'species' ? kind : 'expansion';
  const id = String(slug || '').trim();
  const fallback = cleanKind === 'artist' ? 'Artist' : cleanKind === 'species' ? 'Pokémon' : 'Set';
  return {
    kind: cleanKind,
    listingId: `bundle:${cleanKind}:${id}`.slice(0, 120),
    cardId: '',
    sellerUid: '',
    seller: '',
    cardName: String(name || id || fallback),
    setName: cleanKind === 'expansion' ? String(name || '') : '',
    imageUrl: String(imageUrl || ''),
    path: String(path || ''),
    game: knownGameId(gameId) || game().id,
    pricePkn: 0,
  };
}

export function bundleOf(row) {
  const match = String(row?.listingId || '').match(/^bundle:(artist|expansion|species):(.+)$/);
  if (!match) return null;
  return { kind: match[1], slug: match[2] };
}

let dragSlot;
let blankDrag;
let dragStack;
let dragStackFrame = 0;
let dragStackTarget = { x: 0, y: 0 };
let dragStackPos = [];
let disarmRelease = null;

const STACK_LAG = [0.62, 0.36, 0.28, 0.22, 0.18, 0.16, 0.14, 0.12];
const STACK_NUDGE = [
  { x: 0, y: 0, rot: -1.5 },
  { x: 18, y: 20, rot: 3.5 },
  { x: 34, y: 38, rot: -4.5 },
  { x: 48, y: 52, rot: 5 },
  { x: 60, y: 64, rot: -3 },
  { x: 70, y: 74, rot: 4 },
  { x: 78, y: 82, rot: -2.5 },
  { x: 84, y: 88, rot: 2 },
];

function invisibleDragImage() {
  if (typeof document === 'undefined') return null;
  if (!blankDrag || blankDrag.ownerDocument !== document) {
    blankDrag = document.createElement('canvas');
    blankDrag.width = 1;
    blankDrag.height = 1;
    if (blankDrag.style) {
      blankDrag.style.cssText = 'position:fixed;top:0;left:-32px;width:1px;height:1px;opacity:0;pointer-events:none';
    }
    document.body?.appendChild(blankDrag);
  } else if (!blankDrag.isConnected) {
    document.body?.appendChild(blankDrag);
  }
  return blankDrag;
}

function stopDragStack() {
  if (dragStackFrame) cancelAnimationFrame(dragStackFrame);
  dragStackFrame = 0;
  if (dragStack?.style) dragStack.style.display = 'none';
  dragStack?.remove?.();
  dragStack = null;
  dragStackPos = [];
  document.removeEventListener('dragover', trackDragStack, true);
}

/** Chrome plays a snap-back after mouseup and holds dragend for about two
 * seconds. Accepting the drag on the window makes mouseup a drop, so the
 * pile is removed in that turn instead of waiting for the animation. */
function armInstantDragRelease() {
  if (typeof window === 'undefined' || typeof window.addEventListener !== 'function') return;
  disarmRelease?.();
  const allow = (event) => {
    if (!dragStack && !dragGhost) return;
    event.preventDefault();
  };
  const cleanup = () => {
    window.removeEventListener('dragover', allow, true);
    window.removeEventListener('drop', release, true);
    window.removeEventListener('dragend', release, true);
    disarmRelease = null;
  };
  const release = (event) => {
    if (event?.type === 'drop') event.preventDefault();
    cleanup();
    stopDragStack();
    document.documentElement?.classList?.remove('is-card-dragging');
    try {
      window.dispatchEvent(new CustomEvent('pokoin-card-drag-end'));
    } catch (_) {
      /* jsdom */
    }
  };
  disarmRelease = cleanup;
  window.addEventListener('dragover', allow, true);
  window.addEventListener('drop', release, true);
  window.addEventListener('dragend', release, true);
}

function positionStackNode(node, pos, nudge) {
  node.style.transform = `translate3d(${pos.x - CARD_DRAG_WIDTH / 2}px, ${pos.y - CARD_DRAG_HEIGHT / 2}px, 0) rotate(${nudge.rot}deg)`;
}

function trackDragStack(event) {
  if (!event.clientX && !event.clientY) return;
  dragStackTarget = { x: event.clientX, y: event.clientY };
  if (dragStack && !dragStackFrame) {
    dragStackFrame = requestAnimationFrame(tickDragStack);
  }
}

function tickDragStack() {
  dragStackFrame = 0;
  if (!dragStack) return;
  const nodes = dragStack.children;
  let moving = false;
  for (let i = 0; i < nodes.length; i += 1) {
    const lag = STACK_LAG[i] || 0.2;
    const nudge = STACK_NUDGE[i] || STACK_NUDGE[0];
    const pos = dragStackPos[i];
    const tx = dragStackTarget.x + nudge.x;
    const ty = dragStackTarget.y + nudge.y;
    const dx = tx - pos.x;
    const dy = ty - pos.y;
    if (Math.abs(dx) > 0.25 || Math.abs(dy) > 0.25) {
      pos.x += dx * lag;
      pos.y += dy * lag;
      moving = true;
    } else {
      pos.x = tx;
      pos.y = ty;
    }
    positionStackNode(nodes[i], pos, nudge);
  }
  if (moving) dragStackFrame = requestAnimationFrame(tickDragStack);
}

/** The scans follow the cursor as a pile. One card is still a pile of one. */
function mountDragStack(cards, event) {
  stopDragStack();
  if (typeof document === 'undefined') return;
  const rows = (cards || []).slice(0, 8).filter((row) => row?.imageUrl || row?.cardName);
  if (!rows.length) return;
  const source = rememberWarmImage(dragSourceImage(event));
  const root = document.createElement('div');
  root.className = 'drag-stack';
  root.setAttribute('aria-hidden', 'true');
  const fit = rows.some((row) => row?.kind === 'artist' || row?.kind === 'expansion' || row?.kind === 'species')
    ? 'contain'
    : 'cover';
  rows.forEach((row, index) => {
    // Held tile first; every other pile card must resolve its own warm homepage
    // bitmap (by data-card-id / listing row / leftover filename) — URL-only
    // lookup left secondary layers as black plates.
    // Never trust a shop-row flag as the held source for a listing/card ghost.
    const held = index === 0 && source && !isShopFlagImage(source)
      && (!row.imageUrl || urlsLookSame(
        String(source.currentSrc || source.src || ''),
        row.imageUrl,
        homepageDerivativeUrl(row.imageUrl),
      ))
      ? source
      : null;
    const warm = held || findWarmRowImage(row, held);
    root.appendChild(stackLayerFromWarm(warm, 30 - index, fit));
  });
  dragStackTarget = { x: event.clientX, y: event.clientY };
  dragStackPos = rows.map((_, i) => {
    const nudge = STACK_NUDGE[i] || STACK_NUDGE[0];
    const pos = { x: event.clientX, y: event.clientY };
    if (root.children[i]) positionStackNode(root.children[i], pos, nudge);
    return pos;
  });
  document.body.appendChild(root);
  dragStack = root;
  document.addEventListener('dragover', trackDragStack, true);
  dragStackFrame = requestAnimationFrame(tickDragStack);
  armInstantDragRelease();
}

function paintDragGhost(image, fit = 'cover') {
  if (typeof document === 'undefined') return null;
  const canvas = document.createElement('canvas');
  canvas.style.position = 'fixed';
  canvas.style.top = '0';
  canvas.style.pointerEvents = 'none';
  document.body?.appendChild(canvas);
  if (dragGhost && dragGhost !== canvas) dragGhost.remove?.();
  dragGhost = canvas;
  const ctx = sizeDragCanvas(dragGhost, CARD_DRAG_WIDTH, CARD_DRAG_HEIGHT);
  dragGhost.style.left = `-${CARD_DRAG_WIDTH + 32}px`;
  if (!ctx) return null;
  ctx.clearRect(0, 0, CARD_DRAG_WIDTH, CARD_DRAG_HEIGHT);
  ctx.save();
  ctx.beginPath();
  ctx.roundRect?.(0, 0, CARD_DRAG_WIDTH, CARD_DRAG_HEIGHT, 10);
  if (!ctx.roundRect) ctx.rect(0, 0, CARD_DRAG_WIDTH, CARD_DRAG_HEIGHT);
  ctx.clip();
  ctx.fillStyle = '#07060b';
  ctx.fillRect(0, 0, CARD_DRAG_WIDTH, CARD_DRAG_HEIGHT);
  if (image?.naturalWidth) {
    try {
      const scale = fit === 'contain'
        ? Math.min(CARD_DRAG_WIDTH / image.naturalWidth, CARD_DRAG_HEIGHT / image.naturalHeight)
        : Math.max(CARD_DRAG_WIDTH / image.naturalWidth, CARD_DRAG_HEIGHT / image.naturalHeight);
      const dw = image.naturalWidth * scale;
      const dh = image.naturalHeight * scale;
      ctx.drawImage(image, (CARD_DRAG_WIDTH - dw) / 2, (CARD_DRAG_HEIGHT - dh) / 2, dw, dh);
      ctx.getImageData(0, 0, 1, 1);
    } catch (_) {
      return null;
    }
  }
  ctx.restore();
  return dragGhost;
}

/** A cover that cannot be painted still drags inside this box, never at natural size. */
function fixedDragSlot(src, fit) {
  if (typeof document === 'undefined') return null;
  if (!dragSlot || dragSlot.ownerDocument !== document) {
    dragSlot = document.createElement('img');
    dragSlot.alt = '';
    dragSlot.draggable = false;
    document.body?.appendChild(dragSlot);
  }
  dragSlot.width = CARD_DRAG_WIDTH;
  dragSlot.height = CARD_DRAG_HEIGHT;
  dragSlot.style.position = 'fixed';
  dragSlot.style.top = '0';
  dragSlot.style.left = `-${CARD_DRAG_WIDTH + 48}px`;
  dragSlot.style.width = `${CARD_DRAG_WIDTH}px`;
  dragSlot.style.height = `${CARD_DRAG_HEIGHT}px`;
  dragSlot.style.objectFit = fit === 'cover' ? 'cover' : 'contain';
  dragSlot.style.pointerEvents = 'none';
  dragSlot.style.background = '#07060b';
  const next = String(src || '');
  if (next && dragSlot.getAttribute('src') !== next) dragSlot.src = next;
  return dragSlot;
}

export function writeListingDrag(event, reference) {
  if (!event?.dataTransfer || !reference?.cardName) return;
  const payload = JSON.stringify(reference);
  event.dataTransfer.setData(LISTING_DRAG_TYPE, payload);
  // Chrome drops custom-only payloads from <a>/<button> hosts; text/plain keeps
  // the gesture alive so application/x-pokoin-listing still arrives on drop.
  event.dataTransfer.setData('text/plain', reference.cardName);
  if (reference.path) {
    event.dataTransfer.setData('text/uri-list', reference.path);
  }
  event.dataTransfer.effectAllowed = 'copy';
  const source = rememberWarmImage(dragSourceImage(event));
  // Only soft-decode when nothing on the page is warm yet (text-only artist title).
  // Never assign a network src for a tile/desk image that is already in the DOM.
  if (!source && reference.imageUrl) {
    const homepage = homepageDerivativeUrl(reference.imageUrl) || reference.imageUrl;
    if (!findWarmDocumentImage(homepage) && !findWarmDocumentImage(reference.imageUrl)) {
      preloadDragImage(homepage);
    }
  }
  const stack = dragGhostOf(reference);
  const usePile = stack.length >= 1 && (
    reference.kind === 'cards'
    || reference.kind === 'card'
    || reference.kind === 'listing'
    || reference.kind === 'artist'
    || reference.kind === 'expansion'
    || reference.kind === 'species'
    || !reference.kind
  );
  if (usePile) {
    mountDragStack(stack, event);
    try {
      const blank = invisibleDragImage();
      // Must be in the document — otherwise Chrome keeps the default tile ghost
      // and the custom pile shows beside it.
      if (blank) event.dataTransfer.setDragImage(blank, 0, 0);
    } catch (_) {
      /* the pile is the ghost */
    }
    markCardDragging();
    return;
  }
  const homepage = homepageDerivativeUrl(reference.imageUrl) || reference.imageUrl;
  const image = source
    || findWarmDocumentImage(homepage)
    || findWarmDocumentImage(reference.imageUrl)
    || readyDragImage(homepage)
    || readyDragImage(reference.imageUrl);
  rememberWarmImage(image);
  const fit = reference.kind === 'card' || !reference.kind ? 'cover' : 'contain';
  const painted = paintDragGhost(image, fit);
  const ghost = painted || fixedDragSlot(image?.currentSrc || image?.src || homepage, fit);
  try {
    if (ghost) {
      event.dataTransfer.setDragImage(ghost, CARD_DRAG_WIDTH / 2, CARD_DRAG_HEIGHT / 2);
    }
  } catch (_) {
    /* the browser keeps its default ghost */
  }
  markCardDragging();
  armInstantDragRelease();
}

export function readListingDrag(event) {
  const raw = event?.dataTransfer?.getData?.(LISTING_DRAG_TYPE);
  if (!raw) return null;
  try {
    const data = JSON.parse(raw);
    if (!data || typeof data.cardName !== 'string' || !data.cardName.trim()) return null;
    return data;
  } catch (_) {
    return null;
  }
}
