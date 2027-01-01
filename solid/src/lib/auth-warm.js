import { AUTH_CARDS, cardPicture } from '@market/auth-cards.js';

/** False on data saver and on very slow connections. */
export function mayWarm(connection = typeof navigator === 'undefined' ? null : navigator.connection) {
  return !(connection?.saveData || /(^|-)[23]g$/.test(String(connection?.effectiveType || '')));
}

/** One after the other and last in the queue, so that they never compete with the page in front. */
export async function warmPictures(names, load = loadPicture) {
  for (const name of names) await load(cardPicture(name)).catch(() => {});
}

function loadPicture(src) {
  return new Promise((resolve, reject) => {
    const image = new Image();
    image.fetchPriority = 'low';
    image.decoding = 'async';
    image.onload = resolve;
    image.onerror = reject;
    image.src = src;
  });
}

/**
 * For a visitor who is signed out: the sign-in page's cards, fetched while the page in front is idle, and the page's own
 * code as soon as somebody moves to a sign-in link. Returns the undo.
 */
export function warmSignIn(signedOut) {
  if (!mayWarm()) return () => {};
  let done = false;
  const near = (event) => {
    if (done || !event.target.closest?.('a[href*="/auth"]')) return;
    done = true;
    import('../pages/Auth.jsx').catch(() => { done = false; });
  };
  const signs = ['pointerover', 'touchstart', 'focusin'];
  signs.forEach((name) => addEventListener(name, near, { passive: true }));
  if (signedOut()) void warmPictures(AUTH_CARDS.map((card) => card.face));
  return () => signs.forEach((name) => removeEventListener(name, near));
}
