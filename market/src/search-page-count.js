/**
 * The count the results page headlines for one query, tab and print chip.
 *
 * The typeahead footer must not invent a number: it lists the engine's own
 * capped rows, while the page it links to lists the search page's rows for that
 * tab. Pokémon never sends `print_language` on the wire (api.js — the endpoint
 * returns an empty book when it does), so the payload's `total` counts prints
 * this browser then drops. What the page prints as its own total is
 * `solid/src/pages/Search.jsx`'s `apply()`: the rows its chip kept when the chip
 * is applied here, otherwise the payload's total. This module is that rule, so
 * the footer can state the page's number or none at all — never one that
 * contradicts the list on screen.
 */

import { gamePrintConfig } from './print-config.js';
import { cardsForGamePrint, cardsForPrint } from './search-print.js';

/** True when this chip narrows the window in the browser instead of on the wire. */
export function filtersPrintInBrowser(printLang, gameId = 'pokemon') {
  const want = String(printLang || 'all').trim().toLowerCase();
  if (!want || want === 'all') {
    return false;
  }
  return gamePrintConfig(gameId)?.mode !== 'listing';
}

/**
 * @param {object} [payload] the search page this footer links to (offset 0, the
 *   page's own limit) — its `cards` and `total`, not a suggest-side estimate
 * @param {string} printLang the chip that page opens with
 * @param {string} gameId the site whose rows that page lists
 * @param {number} shownRows rows the dropdown is listing right now
 * @returns {number|null} the page's count, or null when it cannot be known
 */
export function searchPageCount({ payload, printLang, gameId = 'pokemon', shownRows = 0 } = {}) {
  if (!payload) {
    return null;
  }
  const rows = Array.isArray(payload.cards) ? payload.cards : [];
  const kept = filtersPrintInBrowser(printLang, gameId)
    ? (gameId === 'pokemon' ? cardsForPrint : cardsForGamePrint)(rows, printLang, gameId).length
    : null;
  let count;
  if (kept === null) {
    const total = Number(payload.total);
    count = payload.total == null || !Number.isFinite(total) ? null : total;
  } else if (kept || (!rows.length && !payload.hasMore)) {
    // The rows the chip kept, or an exhausted window: what the page will list.
    count = kept;
  } else {
    // A chip that empties a page of rows sends the results page paging further
    // (search-print.js), so its count is not known yet.
    return null;
  }
  // A count under the rows the visitor can see reads as a lie about the list.
  return count !== null && count >= Math.max(0, Number(shownRows) || 0) ? count : null;
}
