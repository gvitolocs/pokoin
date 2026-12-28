/**
 * Search-page print chip.
 *
 * GET /api/marketplace-search-page?print_language=western (and japanese /
 * chinese) returns an empty book: hydrated rows have blank nationality, and
 * the API treats unknown as not-in-bucket. The search bar already classified
 * those same printings. The page asks for the unfiltered window and keeps
 * the chip here, using the expansion nationality the suggest popup uses.
 */

import { printLangMatchesBucket } from './print-bucket.js';
import { rowPrintBucket } from './print-filter.js';
import { matchesGamePrint } from './print-config.js';

export function cardsForPrint(cards, printLang) {
  const want = String(printLang || 'all').trim().toLowerCase();
  if (!want || want === 'all') {
    return cards || [];
  }
  return (cards || []).filter((card) => printLangMatchesBucket(want, rowPrintBucket(card)));
}

/**
 * Results of a game whose print editions its own rows name (print-config.js).
 * `cardsForPrint` above reads the Pokémon expansion-nationality table, which has
 * no Yu-Gi-Oh! or One Piece set in it: on a satellite every row classified
 * through it is `unknown`, and a stored chip then emptied the page.
 */
export function cardsForGamePrint(cards, printLang, gameId) {
  const want = String(printLang || 'all').trim().toLowerCase();
  if (!want || want === 'all') {
    return cards || [];
  }
  return (cards || []).filter((card) => matchesGamePrint(card, want, gameId));
}

/**
 * Walk unfiltered search pages until this print has a card or the window ends.
 * A first page of only the other prints must not paint "No matches".
 */
export async function loadSearchPrintPage({
  fetchPage,
  printLang,
  gameId = 'pokemon',
  offset = 0,
  maxPages = 4,
}) {
  const keep = (rows) => (gameId === 'pokemon'
    ? cardsForPrint(rows, printLang)
    : cardsForGamePrint(rows, printLang, gameId));
  let cursor = Math.max(0, Number(offset) || 0);
  let kept = [];
  let hasMore = false;
  let pages = 0;
  const cap = Math.max(1, Number(maxPages) || 1);
  while (pages < cap) {
    const data = await fetchPage(cursor);
    const raw = data?.cards || [];
    cursor += raw.length;
    kept = kept.concat(keep(raw));
    hasMore = Boolean(data?.hasMore) && raw.length > 0;
    pages += 1;
    if (kept.length || !hasMore) {
      break;
    }
  }
  return { cards: kept, hasMore, nextOffset: cursor };
}
