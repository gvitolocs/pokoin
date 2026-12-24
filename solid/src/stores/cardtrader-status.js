import { createSignal, untrack } from 'solid-js';
import { fetchCardTraderStatus } from '@market/api.js';
import { CT_LINK_DIRECTIONS } from '../components/profile/cardtrader-link.js';
import { authUid, getBearer, signedIn } from './auth.js';
import { authSession } from './session.js';

const VALID_DIRECTIONS = new Set(CT_LINK_DIRECTIONS.map((option) => option.id));

// { uid, connected, oneDayReady, direction } | null — one read per signed-in page load.
const [status, setStatus] = createSignal(null);
let inflightUid = '';
let inflightPromise = null;
// Bumped by every invalidation: a read that started before it is the old document.
let readId = 0;

function currentUid() {
  return String(authUid() || authSession()?.uid || '');
}

/** `?ctLink=both` on a preview board; '' when absent or not a real direction. */
function previewDirection() {
  try {
    const value = new URLSearchParams(globalThis.location?.search || '').get('ctLink') || '';
    return VALID_DIRECTIONS.has(value) ? value : '';
  } catch (_) {
    return '';
  }
}

/**
 * Read the signed-in seller's CardTrader link once per page load, for every
 * screen that needs it. Idempotent: a second caller joins the running request,
 * a caller after a save refetches (see `invalidateCardtraderStatus`).
 */
export function ensureCardtraderStatus() {
  if (!signedIn()) return null;
  const uid = currentUid();
  if (!uid) return null;
  const cached = untrack(status);
  if (cached && cached.uid === uid) return null;
  if (inflightPromise && inflightUid === uid) return inflightPromise;
  const read = ++readId;
  inflightUid = uid;
  inflightPromise = (async () => {
    try {
      const token = await getBearer();
      if (!token || currentUid() !== uid || read !== readId) return;
      const data = await fetchCardTraderStatus(token);
      if (currentUid() !== uid || read !== readId) return;
      const doc = data?.status || null;
      const id = String(doc?.inventorySync?.direction || '');
      setStatus({
        uid,
        connected: doc?.connected === true,
        oneDayReady: doc?.connected === true && doc?.metadata?.oneDayReady === true,
        direction: VALID_DIRECTIONS.has(id) ? id : '',
      });
    } catch (_) {
      // Stay unknown: a screen must not claim CardTrader will be touched on a failed read.
    } finally {
      if (inflightUid === uid && read === readId) {
        inflightUid = '';
        inflightPromise = null;
      }
    }
  })();
  return inflightPromise;
}

/**
 * The seller just changed the link in Profile: the next read must see it. The
 * request already in flight answers with the document from before the change, so
 * it is dropped here too, not only the cached value.
 */
export function invalidateCardtraderStatus() {
  readId += 1;
  inflightUid = '';
  inflightPromise = null;
  setStatus(null);
}

/**
 * The link direction a screen may state as fact, or `''` when it may state
 * nothing: not loaded yet, not connected, or a 1-Day Ready account (Pokoin
 * never pushes inventory there, whatever the stored direction says).
 * A preview board sends no request: it takes `?ctLink=`, else import-only.
 */
export function cardtraderLinkDirection(options = {}) {
  if (options.preview) return previewDirection() || 'ct_to_pokoin';
  const uid = currentUid();
  const cached = status();
  if (!uid || !cached || cached.uid !== uid) return '';
  if (!cached.connected || cached.oneDayReady) return '';
  return cached.direction;
}
