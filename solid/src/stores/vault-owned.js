import { createSignal, untrack } from 'solid-js';
import { fetchOwnedCollection } from '@market/api.js';
import { vaultOwnedCardIds } from '@market/collection-holdings.js';
import { authUid, authUser, getBearer, signedIn } from './auth.js';
import { authSession } from './session.js';

const TTL_MS = 60_000;
const ERROR_RETRY_MS = 10_000;

// { uid: string, ids: Set<string>, fetchedAt: number } | null
const [cache, setCache] = createSignal(null);
let inflightUid = '';
let inflightPromise = null;

function currentUid() {
  return String(authUser()?.uid || authUid() || authSession()?.uid || '');
}

/** Ensure the signed-in visitor's Pokoin Vault card-ID set is loaded and fresh. */
export function ensureVaultOwned() {
  if (!signedIn()) return null;
  const uid = currentUid();
  if (!uid) return null;
  const entry = untrack(cache);
  if (entry && entry.uid === uid && Date.now() - entry.fetchedAt < TTL_MS) {
    return null;
  }
  if (inflightPromise && inflightUid === uid) return inflightPromise;
  inflightUid = uid;
  inflightPromise = (async () => {
    try {
      const token = await getBearer();
      if (!token || !signedIn() || currentUid() !== uid) return;
      const owned = await fetchOwnedCollection(token);
      if (!signedIn() || currentUid() !== uid) return;
      const items = Array.isArray(owned?.items) ? owned.items : [];
      setCache({ uid, ids: vaultOwnedCardIds(items), fetchedAt: Date.now() });
    } catch (_) {
      // Fail closed with a short backoff so Sell now stays hidden without tight retry loops.
      if (signedIn() && currentUid() === uid) {
        setCache((prev) => (prev && prev.uid === uid
          ? { ...prev, fetchedAt: Date.now() - TTL_MS + ERROR_RETRY_MS }
          : { uid, ids: new Set(), fetchedAt: Date.now() - TTL_MS + ERROR_RETRY_MS }));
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

/** Seed the cache when another screen (such as Collection) already fetched owned holdings. */
export function seedVaultOwned(uid, items) {
  const key = String(uid || '').trim();
  if (!key || !Array.isArray(items)) return;
  setCache({ uid: key, ids: vaultOwnedCardIds(items), fetchedAt: Date.now() });
}

/** Clear cached vault ownership so the next check refetches (e.g. after a vault sale or ship request). */
export function invalidateVaultOwned() {
  setCache(null);
}

/**
 * Reactive check: true only when the signed-in visitor currently owns at least
 * one active copy of `cardId` in the Pokoin Vault. Triggers a single cached fetch
 * per user/TTL when signed in; returns false while loading, signed out, or unowned.
 */
export function ownsCardInVault(cardId) {
  if (!signedIn()) return false;
  const uid = currentUid();
  const id = String(cardId || '').trim();
  if (!uid || !id) return false;
  const entry = cache();
  if (!entry || entry.uid !== uid || Date.now() - entry.fetchedAt >= TTL_MS) {
    untrack(() => ensureVaultOwned());
  }
  return Boolean(entry && entry.uid === uid && entry.ids.has(id));
}
