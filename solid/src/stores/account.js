import { createEffect, createSignal } from 'solid-js';
import { AUTH_SESSION_KEY, profileFromSession, writeAuthSession } from '@market/auth-session.js';
import { whenIdle } from '../lib/idle.js';
import { authUid, authUser, getBearer, signedIn } from './auth.js';
import { authSession, refreshSession } from './session.js';

/**
 * Who is signed in, for the header (avatar, PKN chip, menu account card):
 * the profile, availablePkn and the wallet balance. First paint reads the cached session (`pokoin.auth.session`);
 * after it, one REST read of users/{uid} + balances/{uid}
 * (market/src/firestore-rest.js) refreshes them without the Firestore SDK, and again whenever the
 * tab comes back. The fresh values are persisted to the session.
 * The readers (REST, profile shaping, wallet RPC) load with that first read.
 */
const [live, setLive] = createSignal(null);
const [chainBalance, setChainBalance] = createSignal(0);

/** market/src/wallet-chain.js WALLET_ADDRESS_KEY, read without loading that module. */
function savedWalletAddress() {
  try {
    return localStorage.getItem('pokoin.walletAddress') || '';
  } catch (_) {
    return '';
  }
}

function currentUid() {
  return String(authUser()?.uid || authUid() || authSession()?.uid || '');
}

/** useAuth().profile: the users/{uid} doc once read, else the session hint. */
export function accountProfile() {
  if (!signedIn()) return null;
  const doc = live();
  const uid = currentUid();
  if (doc && doc.uid === uid) return doc.profile;
  return profileFromSession(authSession());
}

/** useAuth().availablePkn. */
export function availablePkn() {
  const doc = live();
  if (doc && doc.uid === currentUid()) return doc.availablePkn;
  return Number(authSession()?.availablePkn) || 0;
}

export const accountAdmin = () => Boolean(accountProfile()?.admin);
export const accountSilver = () => Boolean(accountProfile()?.silver);

/** The stored payload, before readAuthSession fills in the role defaults it never learned. */
function sessionStatesSilver(uid) {
  try {
    const parsed = JSON.parse(localStorage.getItem(AUTH_SESSION_KEY) || 'null');
    return String(parsed?.uid || '').trim() === uid && typeof parsed?.silver === 'boolean';
  } catch (_) {
    /* private mode, or no session */
    return false;
  }
}

/**
 * Whether this member's Silver flag is a read answer and not a default: the live
 * users/{uid} doc landed for this uid, or the cached session was written by such a
 * read. The hint written at sign-in states no role, and `profileFromSession` fills
 * `silver: false` for it, so `accountProfile()` alone cannot tell the two apart.
 */
export function accountProfileKnown() {
  if (!signedIn()) return false;
  const uid = currentUid();
  if (!uid) return false;
  const doc = live();
  if (doc && doc.uid === uid) return Boolean(doc.profile);
  return sessionStatesSilver(uid);
}

/** Chrome's chip: the member's spendable Site PKN; signed out, a connected wallet's balance. */
export function pknAmount() {
  if (signedIn()) {
    const pkn = availablePkn();
    if (Number.isFinite(pkn)) return pkn;
  }
  const balance = chainBalance();
  return Number.isFinite(balance) ? balance : 0;
}

let reading = null;
async function readAccount() {
  const token = await getBearer().catch(() => '');
  const uid = currentUid();
  if (!token || !uid || !signedIn()) return;
  const [{ fetchDeskUserDocuments }, { profileFrom }] = await Promise.all([
    import('@market/firestore-rest.js'),
    import('@market/auth-profile.js'),
  ]);
  const docs = await fetchDeskUserDocuments(uid, token);
  if (uid !== currentUid()) return;
  const profile = profileFrom(docs.user || {}, uid);
  const pkn = Number(docs.balance?.availablePkn || 0);
  setLive({ uid, profile, availablePkn: pkn });
  writeAuthSession({
    uid,
    signedIn: true,
    admin: profile.admin,
    silver: profile.silver,
    silverUntil: profile.silverUntil,
    availablePkn: pkn,
    photoUrl: profile.photoUrl,
    username: profile.username,
  });
  refreshSession();
}

/**
 * Optimistic profile edits (React setProfilePhoto / setProfileUsername /
 * setProfileDisplayName): the API already stored the value; the next
 * users/{uid} read confirms it.
 */
export function patchAccountProfile(partial) {
  const uid = currentUid();
  const base = accountProfile();
  if (!uid || !base) return;
  setLive({ uid, profile: { ...base, ...partial }, availablePkn: availablePkn() });
  if ('photoUrl' in partial || 'username' in partial) {
    const session = { ...authSession(), uid, signedIn: true };
    if ('photoUrl' in partial) session.photoUrl = partial.photoUrl;
    if ('username' in partial) session.username = partial.username;
    writeAuthSession(session);
    refreshSession();
  }
}

export function refreshAccount() {
  if (!reading) {
    reading = readAccount().catch(() => {}).finally(() => {
      reading = null;
    });
  }
  return reading;
}

/**
 * Call once from the app shell (needs an owner). Signed in: read the account
 * after the first paint and on every return to the tab (listener only while
 * signed in). Signed out with a connected wallet: read its chain balance.
 */
export function watchAccount() {
  createEffect(signedIn, (on) => {
    if (!on) {
      setLive(null);
      let live = true;
      const cancel = whenIdle(async () => {
        // The wallet module (and its RPC) loads only for a browser that connected one.
        if (!savedWalletAddress()) {
          setChainBalance(0);
          return;
        }
        const { fetchWalletBalance, readWalletAddress } = await import('@market/wallet-chain.js');
        const address = readWalletAddress().toLowerCase();
        const balance = address ? await fetchWalletBalance(address).then((next) => next.balance, () => 0) : 0;
        if (live) setChainBalance(balance);
      });
      return () => {
        live = false;
        cancel();
      };
    }
    const cancel = whenIdle(() => refreshAccount());
    const onVisible = () => {
      if (document.visibilityState === 'visible') refreshAccount();
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      cancel();
      document.removeEventListener('visibilitychange', onVisible);
    };
  });
}
