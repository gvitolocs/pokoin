/**
 * Keeps the sign-in page light. A computer that cannot draw it smoothly gets the same picture standing still, and a page
 * that nobody touches rests, so that it does not keep a laptop warm.
 */
export const REST_AFTER_MS = 20 * 1000;
const SETTLE_MS = 1400;
const SAMPLE = 30;

/** True when the middle one of these frame times is longer than about 40 frames a second allow. */
export function isSlow(frames) {
  if (frames.length < 8) return false;
  const sorted = [...frames].sort((a, b) => a - b);
  return sorted[Math.floor(sorted.length / 2)] > 24;
}

/** `root` gets `is-calm` and `is-resting`. Returns the undo. */
export function keepLight(root, win = window) {
  let frame = 0;
  let last = 0;
  let resting = 0;
  const frames = [];
  const sample = (at) => {
    if (last) frames.push(at - last);
    last = at;
    if (frames.length < SAMPLE) frame = win.requestAnimationFrame(sample);
    else if (!win.document.hidden && isSlow(frames)) root.classList.add('is-calm');
  };
  const begin = win.setTimeout(() => { frame = win.requestAnimationFrame(sample); }, SETTLE_MS);
  const wake = () => {
    win.clearTimeout(resting);
    root.classList.remove('is-resting');
    resting = win.setTimeout(() => root.classList.add('is-resting'), REST_AFTER_MS);
  };
  const signs = ['pointermove', 'pointerdown', 'keydown'];
  signs.forEach((name) => win.addEventListener(name, wake, { passive: true }));
  wake();
  return () => {
    win.clearTimeout(begin);
    win.clearTimeout(resting);
    win.cancelAnimationFrame(frame);
    signs.forEach((name) => win.removeEventListener(name, wake));
  };
}
