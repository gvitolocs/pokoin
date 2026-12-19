/** Desk identity from marketplace-card-page, keyed by public card id. */

import { cardPageMatchesId } from './card-response.js';
import { game as currentGame } from './game.js';

const PREFIX = 'pokoin.cardPage.v3.';
export const CARD_PAGE_TTL_MS = 12 * 60 * 60 * 1000;
const MEMORY_CAP = 160;
/** localStorage copies (~20–40 KB each). Uncapped they filled the 5 MB quota,
 * after which every setItem on the site threw — the cart's crashed the app. */
export const CARD_PAGE_STORE_CAP = 80;
const memory = new Map();
const cleanedStores = new WeakSet();

function store() {
  try {
    const local = globalThis.localStorage;
    if (local && typeof local.getItem === 'function') {
      if (!cleanedStores.has(local)) {
        const retired = [];
        for (let i = 0; i < local.length; i += 1) {
          const key = local.key(i);
          if (key?.startsWith("pokoin.cardPage.v1.") || key?.startsWith("pokoin.cardPage.v2.")) retired.push(key);
        }
        retired.forEach((key) => local.removeItem(key));
        cleanedStores.add(local);
      }
      return local;
    }
  } catch {
    /* private mode */
  }
  return null;
}

function keyOf(cardId, lang = 'en', gameId = currentGame().id) {
  const id = String(cardId || '').trim();
  if (!/^\d+$/.test(id)) {
    return '';
  }
  return `${PREFIX}${gameId}:${String(lang || 'en').toLowerCase()}:${id}`;
}

function isPayload(payload) {
  return Boolean(payload?.card && (payload.card.id || payload.card.card_id));
}

function isFresh(payload, cardId, gameId) {
  return cardPageMatchesId(cardId, payload, { gameId }) && Date.now() - Number(payload.savedAt || 0) <= CARD_PAGE_TTL_MS;
}

function slimPage(data) {
  if (!isPayload(data)) {
    return null;
  }
  const { offers: _offers, ...page } = data;
  return {
    ...page,
    savedAt: Number(data.savedAt) || Date.now(),
  };
}

export function peekStoredCardPage(cardId, { lang = 'en', gameId = currentGame().id } = {}) {
  const key = keyOf(cardId, lang, gameId);
  if (!key) {
    return null;
  }
  if (memory.has(key)) {
    const hit = memory.get(key);
    return isFresh(hit, cardId, gameId) ? hit : null;
  }
  const storage = store();
  if (!storage) {
    return null;
  }
  try {
    const parsed = JSON.parse(storage.getItem(key) || 'null');
    if (!isFresh(parsed, cardId, gameId)) {
      storage.removeItem(key);
      return null;
    }
    memory.set(key, parsed);
    return parsed;
  } catch {
    return null;
  }
}

export function rememberStoredCardPage(cardId, data, { lang = 'en', gameId = currentGame().id } = {}) {
  const key = keyOf(cardId, lang, gameId);
  const page = slimPage(data);
  if (!key || !page || !cardPageMatchesId(cardId, page, { gameId })) {
    return;
  }
  memory.delete(key);
  memory.set(key, page);
  while (memory.size > MEMORY_CAP) {
    memory.delete(memory.keys().next().value);
  }
  const storage = store();
  if (!storage) {
    return;
  }
  const raw = JSON.stringify(page);
  try {
    storage.setItem(key, raw);
  } catch {
    // Quota: drop every stored card page, then try once more.
    pruneStoredCardPages(0);
    try {
      storage.setItem(key, raw);
    } catch {
      return;
    }
  }
  pruneStoredCardPages(CARD_PAGE_STORE_CAP);
}

function savedAtOf(raw) {
  // slimPage puts savedAt last, so it sits at the end of the JSON.
  const match = String(raw || '').slice(-40).match(/"savedAt":(\d+)\}$/);
  return match ? Number(match[1]) : 0;
}

/** Keep only the newest `keep` card pages in localStorage (0 clears them all). */
export function pruneStoredCardPages(keep = CARD_PAGE_STORE_CAP) {
  const storage = store();
  if (!storage) {
    return 0;
  }
  try {
    const rows = [];
    for (let i = 0; i < storage.length; i += 1) {
      const key = storage.key(i);
      if (key && key.startsWith(PREFIX)) {
        rows.push([key, savedAtOf(storage.getItem(key))]);
      }
    }
    if (rows.length <= keep) {
      return 0;
    }
    rows.sort((a, b) => b[1] - a[1]);
    const drop = rows.slice(Math.max(0, keep));
    for (const [key] of drop) {
      storage.removeItem(key);
    }
    return drop.length;
  } catch {
    return 0;
  }
}
const SESSION_KEY = 'pokoin.cardSession.v1';
export const CARD_SESSION_TTL_MS = 30 * 60 * 1000;
const SESSION_CAP = 240;
let sessionFreshMap = null;

function readSessionMap() {
  if (sessionFreshMap) return sessionFreshMap;
  sessionFreshMap = new Map();
  try {
    const raw = globalThis.sessionStorage?.getItem(SESSION_KEY);
    if (raw) {
      const parsed = JSON.parse(raw);
      if (parsed && typeof parsed === 'object') {
        const now = Date.now();
        for (const [k, at] of Object.entries(parsed)) {
          const ts = Number(at) || 0;
          if (ts > 0 && now - ts <= CARD_SESSION_TTL_MS) {
            sessionFreshMap.set(k, ts);
          }
        }
      }
    }
  } catch {
    /* private mode */
  }
  return sessionFreshMap;
}

function flushSessionMap(map) {
  try {
    if (!globalThis.sessionStorage) return;
    globalThis.sessionStorage.setItem(SESSION_KEY, JSON.stringify(Object.fromEntries(map)));
  } catch {
    /* quota / private mode */
  }
}

/** Mark a card page as freshly fetched from the network during this browser session. */
export function markCardSessionFresh(cardId, { lang = 'en', gameId = currentGame().id } = {}) {
  const key = keyOf(cardId, lang, gameId);
  if (!key) return;
  const map = readSessionMap();
  map.delete(key);
  map.set(key, Date.now());
  while (map.size > SESSION_CAP) {
    map.delete(map.keys().next().value);
  }
  flushSessionMap(map);
}

/** True when this card was already fetched from the network in this session (within 30 min). */
export function isCardSessionFresh(cardId, { lang = 'en', gameId = currentGame().id } = {}) {
  const key = keyOf(cardId, lang, gameId);
  if (!key) return false;
  const map = readSessionMap();
  const ts = map.get(key) || 0;
  if (!ts) return false;
  if (Date.now() - ts > CARD_SESSION_TTL_MS) {
    map.delete(key);
    return false;
  }
  return true;
}

/** Test hook. */
export function resetCardSessionCache() {
  memory.clear();
  sessionFreshMap = null;
}
