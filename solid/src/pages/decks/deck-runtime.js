import { createSignal } from 'solid-js';
import { getJson, fetchCheapestPricePknMap, fetchListings, fetchOwnedCollection } from '@market/api.js';
import { deckApi } from '@market/decks/deck-api.js';
import { buildDeckIndex, loadDeckCards } from '@market/decks/deck-index.js';
import { createDeckStore } from '@market/decks/deck-store.js';
import { defaultFormat } from '@market/decks/deck-rules.js';
import { inventoryBooks } from '@market/inventory-book.js';
import { splitOwnedDesk } from '@market/collection-holdings.js';
import { authUid, getBearer, signedIn } from '../../stores/auth.js';
import { ensureOwnedCards, ownedCardIndex } from '../../stores/owned-cards.js';
import { ownedCountsFromCollection, ownedSetToCounts } from '../../components/decks/deck-format.js';
import {
  allowDeckPreview,
  createPreviewDeckApi,
  previewDeckCardsPayload,
  previewListingsFor,
  previewOwnedCounts,
  previewPriceMap,
} from './preview.js';

let liveStore = null;
let previewStore = null;
let previewApi = null;
let lastAuthKey = '';
const previewIndexCache = new Map();

function createBearerDeckApi() {
  async function authHeaders(extra = {}) {
    const token = await getBearer();
    const headers = { ...extra };
    if (token) headers.Authorization = `Bearer ${token}`;
    return headers;
  }
  return deckApi({
    async getJson(path) {
      return getJson(path, { headers: await authHeaders(), cache: 'no-store' });
    },
    async postJson(path, body) {
      return getJson(path, {
        method: 'POST',
        headers: await authHeaders({ 'Content-Type': 'application/json' }),
        body: JSON.stringify(body),
        cache: 'no-store',
      });
    },
  });
}

function getPreviewApi() {
  if (!previewApi) previewApi = createPreviewDeckApi();
  return previewApi;
}

/** Whether dev preview mode (`?deckPreview=1`) is active for this page. */
export function isDeckPreview(search = '') {
  return allowDeckPreview(search);
}

function memoryStorage() {
  const map = new Map();
  return {
    get length() { return map.size; },
    key(i) { return [...map.keys()][i] ?? null; },
    getItem(k) { return map.has(k) ? map.get(k) : null; },
    setItem(k, v) { map.set(k, String(v)); },
    removeItem(k) { map.delete(k); },
  };
}

/** Shared singleton store (live or dev preview) synced with auth state. */
export function getDeckStore(preview = false) {
  if (preview) {
    if (!previewStore) {
      previewStore = createDeckStore({
        api: getPreviewApi(),
        storage: memoryStorage(),
        signedIn: true,
        uid: 'preview-user',
      });
      void previewStore.syncOnSignIn('preview-user');
    }
    return previewStore;
  }
  if (!liveStore) {
    liveStore = createDeckStore({
      api: createBearerDeckApi(),
      signedIn: signedIn(),
      uid: authUid() || null,
    });
  }
  return liveStore;
}

/** Reactive wrapper around `getDeckStore(preview)` that mirrors auth changes. */
export function useDeckStore(preview = false) {
  const store = getDeckStore(preview);
  const [snap, setSnap] = createSignal(store.getState());
  const unsub = store.subscribe(setSnap);

  if (!preview) {
    const nextAuthKey = `${signedIn() ? 1 : 0}:${authUid()}`;
    if (nextAuthKey !== lastAuthKey) {
      lastAuthKey = nextAuthKey;
      void store.setSignedIn(signedIn(), authUid() || null);
    }
  }

  return { store, state: snap, dispose: unsub };
}

/** Sync live deck store when auth transitions. */
export function syncDeckAuth() {
  const store = getDeckStore(false);
  const nextAuthKey = `${signedIn() ? 1 : 0}:${authUid()}`;
  if (nextAuthKey === lastAuthKey) return;
  lastAuthKey = nextAuthKey;
  void store.setSignedIn(signedIn(), authUid() || null);
}

/** Load a game's card index (mocked in dev preview mode; empty index when no facts exist). */
export async function loadDeckIndex(gameId, { preview = false, onUpdate } = {}) {
  const id = String(gameId || 'pokemon').trim().toLowerCase();
  if (preview) {
    if (!previewIndexCache.has(id)) {
      const payload = previewDeckCardsPayload(id);
      if (!payload) {
        const empty = buildDeckIndex({ game: id, version: 'missing', count: 0, cards: [] });
        empty.noFacts = true;
        previewIndexCache.set(id, empty);
      } else {
        previewIndexCache.set(id, buildDeckIndex(payload));
      }
    }
    return previewIndexCache.get(id);
  }
  return loadDeckCards(id, { onUpdate });
}

/** Create a new deck draft for `gameId` with its default format. */
export function createDeckForGame(gameId, { name = '', format = '', preview = false, items = [] } = {}) {
  const id = String(gameId || 'pokemon').trim().toLowerCase();
  const fmt = format || defaultFormat(id) || 'standard';
  const store = getDeckStore(preview);
  return store.createDeck({
    game: id,
    format: fmt,
    name: name || 'Untitled deck',
    items,
  });
}

/** Load cheapest prices map for card IDs (chunks of 50). */
export async function fetchDeckPrices(cardIds, gameId, preview = false) {
  const unique = [...new Set((cardIds || []).map((x) => String(x || '').trim()).filter((x) => /^\d+$/.test(x)))];
  if (!unique.length) return {};
  if (preview) return previewPriceMap(unique);
  const out = {};
  for (let i = 0; i < unique.length; i += 50) {
    const chunk = unique.slice(i, i + 50);
    const map = await fetchCheapestPricePknMap(chunk, { game: gameId }).catch(() => ({}));
    Object.assign(out, map || {});
  }
  return out;
}

/** Load live listings for Buy missing. */
export async function fetchDeckCardListings(cardId, preview = false) {
  if (preview) return previewListingsFor(cardId);
  const data = await fetchListings(cardId, { limit: 60 }).catch(() => null);
  return data?.listings || [];
}

const OWNED_TTL_MS = 60_000;
const [ownedCountsCache, setOwnedCountsCache] = createSignal(null);
let ownedCountsInflight = null;
let ownedCountsUid = '';

function ensureDeckOwnedCounts(uid) {
  const cur = ownedCountsCache();
  if (cur && cur.uid === uid && Date.now() - cur.fetchedAt < OWNED_TTL_MS) return;
  if (ownedCountsInflight && ownedCountsUid === uid) return;
  ownedCountsUid = uid;
  ownedCountsInflight = (async () => {
    try {
      const token = await getBearer();
      if (!token || !signedIn() || authUid() !== uid) return;
      const owned = await fetchOwnedCollection(token);
      const items = Array.isArray(owned?.items) ? owned.items : [];
      const listings = inventoryBooks.peek(uid, 'all')?.rows || [];
      setOwnedCountsCache({
        uid,
        counts: ownedCountsFromCollection(items, listings, splitOwnedDesk),
        fetchedAt: Date.now(),
      });
    } catch {
      // Keep fallback ID-set counts until next retry.
    } finally {
      if (ownedCountsUid === uid) {
        ownedCountsInflight = null;
        ownedCountsUid = '';
      }
    }
  })();
}

/** Current owned-card count map with real quantities from holdings + unlinked listings. */
export function getDeckOwnedCounts(preview = false) {
  if (preview) return previewOwnedCounts();
  if (!signedIn()) return new Map();
  const uid = authUid();
  if (uid) ensureDeckOwnedCounts(uid);
  const cached = ownedCountsCache();
  if (cached && cached.uid === uid) return cached.counts;
  ensureOwnedCards();
  return ownedSetToCounts(ownedCardIndex().ownedIds);
}

/** Load a public shared deck without auth. */
export async function fetchSharedDeck(shareId, preview = false) {
  if (preview) return getPreviewApi().getShared(shareId);
  return getJson(`/api/marketplace-decks?share=${encodeURIComponent(String(shareId))}`, { cache: 'no-store' });
}

/** Preserve `?deckPreview=1` when moving between deck screens in dev. */
export function deckHref(path, preview = false) {
  if (!preview) return path;
  return path.includes('?') ? `${path}&deckPreview=1` : `${path}?deckPreview=1`;
}
