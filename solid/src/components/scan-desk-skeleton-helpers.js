const SCAN_VIEW_KEY = 'scan:view';
const GRID_ZOOM_KEY = 'pokoin.gridZoom';
const RAIL_STORAGE_KEY = 'pokoin.sellerRailCollapsed';

export function isScanDeskPath(pathname) {
  return /(?:^|\/)(?:dashboard|inventory)\/scan(?:\/|$)/.test(String(pathname || ''));
}

export function readSavedScanView(storage = globalThis.localStorage) {
  try {
    return storage?.getItem?.(SCAN_VIEW_KEY) === 'grid' ? 'grid' : 'table';
  } catch (_) {
    return 'table';
  }
}

export function readSavedScanZoom(storage = globalThis.localStorage) {
  try {
    const raw = Number(storage?.getItem?.(GRID_ZOOM_KEY));
    if (Number.isFinite(raw) && raw >= 1 && raw <= 9) return Math.round(raw);
  } catch (_) { /* private mode */ }
  return 5;
}

export function readSavedRailCollapsed(storage = globalThis.localStorage) {
  try {
    const raw = storage?.getItem?.(RAIL_STORAGE_KEY);
    return raw === '1' || raw === 'true';
  } catch (_) {
    return false;
  }
}
