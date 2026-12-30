import { createSignal, untrack } from 'solid-js';
import { fetchOwnedCardIds, onOwnershipMutation } from '@market/api.js';
import {
  collectionOwnedCardIds,
  isCardOwned,
  listedOwnedCardIds,
  unionIdSets,
} from '@market/set-ownership.js';
import { authUid, authUser, getBearer, signedIn } from './auth.js';
import { authSession } from './session.js';

const TTL_MS = 60_000;
const ERROR_RETRY_MS = 10_000;

const EMPTY_OWNERSHIP = Object.freeze({
  ownedIds: new Set(),
  collectionIds: new Set(),
  listedIds: new Set(),
  ready: false,
});

// { uid, ownedIds, collectionIds, listedIds, etag, fetchedAt, ready } | null
const [cache, setCache] = createSignal(null);
let inflightUid = '';
let inflightPromise = null;

function currentUid() {
  return String(authUser()?.uid || authUid() || authSession()?.uid || '');
}

function toIdSet(values) {
  const out = new Set();
  for (const raw of values || []) {
    const id = String(raw ?? '').trim();
    if (id) out.add(id);
  }
  return out;
}

/**
 * Ensure the signed-in visitor's canonical owned card-ID index (union of
 * collection holdings + active/paused listings) is loaded and fresh.
 * Revalidates with ETag / 304 Not Modified after the TTL window.
 */
export function ensureOwnedCards() {
  if (!signedIn()) return null;
  const uid = currentUid();
  if (!uid) return null;
  const entry = untrack(cache);
  if (entry && entry.uid === uid && Date.now() - entry.fetchedAt < TTL_MS) {
    return null;
  }
  if (inflightPromise && inflightUid === uid) return inflightPromise;
  inflightUid = uid;
  const priorEtag = entry && entry.uid === uid ? entry.etag : '';
  inflightPromise = (async () => {
    try {
      const token = await getBearer();
      if (!token || !signedIn() || currentUid() !== uid) return;
      const result = await fetchOwnedCardIds(token, { etag: priorEtag });
      if (!signedIn() || currentUid() !== uid) return;
      if (result.notModified) {
        setCache((prev) => (prev && prev.uid === uid
          ? { ...prev, etag: result.etag || prev.etag, fetchedAt: Date.now(), ready: true }
          : prev));
        return;
      }
      const data = result.data || {};
      const collectionIds = toIdSet(data.collectionCardIds);
      const listedIds = toIdSet(data.listedCardIds);
      const ownedIds = Array.isArray(data.ownedCardIds)
        ? toIdSet(data.ownedCardIds)
        : unionIdSets(collectionIds, listedIds);
      setCache({
        uid,
        ownedIds,
        collectionIds,
        listedIds,
        etag: result.etag || '',
        fetchedAt: Date.now(),
        ready: true,
      });
    } catch (_) {
      if (signedIn() && currentUid() === uid) {
        setCache((prev) => (prev && prev.uid === uid
          ? { ...prev, fetchedAt: Date.now() - TTL_MS + ERROR_RETRY_MS }
          : {
            uid,
            ownedIds: new Set(),
            collectionIds: new Set(),
            listedIds: new Set(),
            etag: '',
            fetchedAt: Date.now() - TTL_MS + ERROR_RETRY_MS,
            ready: false,
          }));
      }
    } finally {
      if (inflightUid === uid) {
        inflightUid = '';
        inflightPromise = null;
      }
    }
  })();
  return inflightPromise;
}

/** Seed collection IDs when CollectionHoldings already loaded `user_card_collections`. */
export function seedOwnedCollection(uid, items) {
  const key = String(uid || '').trim();
  if (!key || !Array.isArray(items)) return;
  const collectionIds = collectionOwnedCardIds(items);
  setCache((prev) => {
    const listedIds = prev && prev.uid === key ? prev.listedIds : new Set();
    return {
      uid: key,
      ownedIds: unionIdSets(collectionIds, listedIds),
      collectionIds,
      listedIds,
      etag: '',
      fetchedAt: prev && prev.uid === key ? prev.fetchedAt : 0,
      ready: true,
    };
  });
}

/** Seed active/paused listing IDs when MyPokoin already loaded the full owner book. */
export function seedOwnedListings(uid, listings) {
  const key = String(uid || '').trim();
  if (!key || !Array.isArray(listings)) return;
  const listedIds = listedOwnedCardIds(listings);
  setCache((prev) => {
    const collectionIds = prev && prev.uid === key ? prev.collectionIds : new Set();
    return {
      uid: key,
      ownedIds: unionIdSets(collectionIds, listedIds),
      collectionIds,
      listedIds,
      etag: '',
      fetchedAt: prev && prev.uid === key ? prev.fetchedAt : 0,
      ready: true,
    };
  });
}

/** Clear cached ownership so the next read revalidates against the backend. */
export function invalidateOwnedCards() {
  setCache((prev) => (prev ? { ...prev, etag: '', fetchedAt: 0 } : null));
}

onOwnershipMutation(() => {
  invalidateOwnedCards();
});

/**
 * Reactive owned-card sets for the current visitor.
 * Returns empty sets when signed out; triggers one cached backend read per TTL
 * when signed in.
 */
export function ownedCardIndex() {
  if (!signedIn()) return EMPTY_OWNERSHIP;
  const uid = currentUid();
  if (!uid) return EMPTY_OWNERSHIP;
  const entry = cache();
  if (!entry || entry.uid !== uid || Date.now() - entry.fetchedAt >= TTL_MS) {
    untrack(() => ensureOwnedCards());
  }
  if (!entry || entry.uid !== uid) return EMPTY_OWNERSHIP;
  return entry;
}

/** Reactive boolean: true when the signed-in visitor owns `card` in collection or listings. */
export function ownsCard(card) {
  return isCardOwned(card, ownedCardIndex().ownedIds);
}
