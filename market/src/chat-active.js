/**
 * Whether this browser may say "the person is here now".
 *
 * A page that is merely open is not a person: a background tab polls for its
 * unread badge exactly like a foreground one, so it must not read as activity.
 * The answer is therefore two things at once — the page is shown, and mouse,
 * touch or keyboard was used on it within the last five minutes. Input is
 * remembered from passive listeners and read when a request is built, so there
 * is no timer, no interval and nothing to stop.
 */

/** How long after the last input a page still counts as used. */
export const ACTIVE_IDLE_MS = 5 * 60 * 1000;

let lastInputAt = 0;
let watching = false;

/**
 * The rule on its own, so it can be answered for any page and any clock:
 * a hidden page is never active, and a visible one is active only while the
 * last input is inside the window.
 */
export function isActive(visible, inputAt, now = Date.now()) {
  if (!visible) return false;
  if (!Number.isFinite(inputAt) || inputAt <= 0) return false;
  return now - inputAt <= ACTIVE_IDLE_MS;
}

/** This browser's page, as far as it is known: no document means no page. */
export function pageVisible() {
  return globalThis.document?.visibilityState === 'visible';
}

/** Remember that the person used this page. */
export function markActivity(now = Date.now()) {
  lastInputAt = now;
}

/** What the last remembered input was, for a page that has to ask. */
export function lastActivityAt() {
  return lastInputAt;
}

/** `active=1` when a chat call made now means "the person is here". */
export function activeFlag(now = Date.now()) {
  return isActive(pageVisible(), lastInputAt, now) ? '1' : '';
}

/**
 * Start remembering input. Passive and once per page: nothing is read from the
 * events, nothing is prevented, and no work happens between them — the listener
 * only notes the moment. Mouse and touch both arrive as `pointerdown`, with
 * `touchstart` for a browser that has no pointer events.
 */
export function watchActivity() {
  if (watching || typeof globalThis.addEventListener !== 'function') return;
  watching = true;
  const note = () => markActivity();
  for (const type of ['pointerdown', 'touchstart', 'keydown']) {
    globalThis.addEventListener(type, note, { passive: true });
  }
}
