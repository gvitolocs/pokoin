/**
 * Visual card grid zoom levels (1..9), matching PowerTools' nine-step card
 * density scale from compact shelf overview to large inspection tiles.
 */

export const GRID_ZOOM_MIN = 1;
export const GRID_ZOOM_MAX = 9;
export const GRID_ZOOM_DEFAULT = 5;
export const GRID_ZOOM_KEY = 'pokoin.gridZoom';

const SPECS = {
  1: { level: 1, tileMinPx: 124, fontScale: 0.78, badgePx: 21 },
  2: { level: 2, tileMinPx: 144, fontScale: 0.84, badgePx: 24 },
  3: { level: 3, tileMinPx: 166, fontScale: 0.9, badgePx: 26 },
  4: { level: 4, tileMinPx: 190, fontScale: 0.95, badgePx: 27 },
  5: { level: 5, tileMinPx: 218, fontScale: 1, badgePx: 28 },
  6: { level: 6, tileMinPx: 248, fontScale: 1.06, badgePx: 29 },
  7: { level: 7, tileMinPx: 278, fontScale: 1.12, badgePx: 31 },
  8: { level: 8, tileMinPx: 310, fontScale: 1.18, badgePx: 33 },
  9: { level: 9, tileMinPx: 345, fontScale: 1.24, badgePx: 34 },
};

export function clampGridZoom(value) {
  const num = Math.round(Number(value));
  if (!Number.isFinite(num)) return GRID_ZOOM_DEFAULT;
  return Math.max(GRID_ZOOM_MIN, Math.min(GRID_ZOOM_MAX, num));
}

export function gridZoomSpec(level = GRID_ZOOM_DEFAULT) {
  return SPECS[clampGridZoom(level)];
}

export function gridZoomStyle(level = GRID_ZOOM_DEFAULT) {
  const spec = gridZoomSpec(level);
  return {
    '--grid-tile-min': `${spec.tileMinPx}px`,
    '--grid-font-scale': String(spec.fontScale),
    '--grid-badge-px': `${spec.badgePx}px`,
  };
}

export function readGridZoom(storage = globalThis.localStorage) {
  try {
    const raw = storage?.getItem?.(GRID_ZOOM_KEY);
    if (raw == null || raw === '') return GRID_ZOOM_DEFAULT;
    return clampGridZoom(raw);
  } catch (_) {
    return GRID_ZOOM_DEFAULT;
  }
}

export function writeGridZoom(level, storage = globalThis.localStorage) {
  const next = clampGridZoom(level);
  try {
    storage?.setItem?.(GRID_ZOOM_KEY, String(next));
  } catch (_) { /* private mode */ }
  return next;
}
