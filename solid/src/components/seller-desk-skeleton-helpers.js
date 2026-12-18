import { isScanDeskPath, readSavedRailCollapsed } from './scan-desk-skeleton-helpers.js';

export { readSavedRailCollapsed };

const SELLER_DESK_RE = /(?:^|\/)(?:mypokoin(?:\/|$)|stock(?:\/|$)|sales(?:\/|$)|orders(?:\/|$)|bought(?:\/|$)|inventory\/sync-review(?:\/|$))/;
const POWER_TOOLS_RE = /(?:^|\/)mypokoin\/(?:tax|fulfilment|bulk-edit|relist|expansion-bulk|rarity-floors|jobs)(?:\/|$)/;

/** True for routes that mount `<StockNav />` (the left `.seller-rail` workspace shell). */
export function isSellerDeskPath(pathname) {
  const path = String(pathname || '');
  if (!path || isScanDeskPath(path)) return false;
  return SELLER_DESK_RE.test(path);
}

/** True for the 7 Power Tools pages (`pt-page`) that render a 4-stat summary row + cards. */
export function isPowerToolsPath(pathname) {
  return POWER_TOOLS_RE.test(String(pathname || ''));
}
