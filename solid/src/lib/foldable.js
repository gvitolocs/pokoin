/**
 * Foldable device posture & viewport-segment detection for pokoin-web.
 *
 * Uses W3C Device Posture API (`navigator.devicePosture`) and Viewport Segments
 * API (`window.viewport.segments`) when available, with clean viewport-geometry
 * fallbacks for narrow outer cover screens (<= 380px, e.g. Galaxy Z Fold 344px)
 * and unfolded near-square inner screens (721px–960px).
 */

export const COVER_MAX_WIDTH = 380;
export const UNFOLDED_MIN_WIDTH = 721;
export const UNFOLDED_MAX_WIDTH = 960;

/**
 * Pure classifier for foldable viewport modes.
 * @returns {{
 *   mode: 'cover' | 'phone' | 'unfolded' | 'book' | 'tabletop' | 'desktop',
 *   posture: 'continuous' | 'folded',
 *   hinge: 'none' | 'vertical' | 'horizontal',
 *   segments: number,
 * }}
 */
export function classifyFoldViewport({ width = 1280, height = 800, posture = 'continuous', segments = [] } = {}) {
  const segs = Array.isArray(segments) ? segments : [];
  const normPosture = posture === 'folded' ? 'folded' : 'continuous';

  if (segs.length >= 2) {
    const a = segs[0];
    const b = segs[1];
    // Side-by-side segments => vertical hinge (book posture).
    if (Math.abs((b.left ?? 0) - (a.left ?? 0)) > Math.abs((b.top ?? 0) - (a.top ?? 0))) {
      return { mode: 'book', posture: normPosture, hinge: 'vertical', segments: segs.length };
    }
    // Stacked segments => horizontal hinge (tabletop / flex posture).
    return { mode: 'tabletop', posture: normPosture, hinge: 'horizontal', segments: segs.length };
  }

  if (width > 0 && width <= COVER_MAX_WIDTH) {
    return { mode: 'cover', posture: normPosture, hinge: 'none', segments: Math.max(1, segs.length) };
  }
  if (width > 0 && width <= 720) {
    return { mode: 'phone', posture: normPosture, hinge: 'none', segments: Math.max(1, segs.length) };
  }
  const ratio = height > 0 ? width / height : 1.6;
  if (width >= UNFOLDED_MIN_WIDTH && width <= UNFOLDED_MAX_WIDTH && ratio >= 0.65 && ratio <= 1.45) {
    return { mode: 'unfolded', posture: normPosture, hinge: 'none', segments: Math.max(1, segs.length) };
  }
  return { mode: 'desktop', posture: normPosture, hinge: 'none', segments: Math.max(1, segs.length) };
}

export function readFoldState(win = typeof window !== 'undefined' ? window : null) {
  if (!win) return classifyFoldViewport();
  const width = win.innerWidth || 1280;
  const height = win.innerHeight || 800;
  const posture = win.navigator?.devicePosture?.type || 'continuous';
  const segments = win.viewport?.segments || win.visualViewport?.segments || [];
  return classifyFoldViewport({ width, height, posture, segments });
}

/**
 * Syncs `data-fold-mode`, `data-fold-posture`, and `data-fold-hinge` onto
 * `<html>` and dispatches `pokoin-fold-change` whenever the foldable state
 * transitions (e.g., folding/unfolding mid-session).
 */
export function installFoldableAttributes() {
  if (typeof window === 'undefined' || typeof document === 'undefined') return () => {};
  const root = document.documentElement;
  let lastKey = '';

  const sync = () => {
    const state = readFoldState(window);
    const key = `${state.mode}|${state.posture}|${state.hinge}|${state.segments}`;
    if (key === lastKey) return;
    lastKey = key;
    root.dataset.foldMode = state.mode;
    root.dataset.foldPosture = state.posture;
    root.dataset.foldHinge = state.hinge;
    window.dispatchEvent(new CustomEvent('pokoin-fold-change', { detail: state }));
  };

  sync();
  window.addEventListener('resize', sync, { passive: true });
  window.addEventListener('orientationchange', sync, { passive: true });
  window.visualViewport?.addEventListener?.('resize', sync, { passive: true });
  window.navigator?.devicePosture?.addEventListener?.('change', sync);

  return () => {
    window.removeEventListener('resize', sync);
    window.removeEventListener('orientationchange', sync);
    window.visualViewport?.removeEventListener?.('resize', sync);
    window.navigator?.devicePosture?.removeEventListener?.('change', sync);
  };
}
