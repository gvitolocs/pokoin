/**
 * The Scan desk's one-click reference market: open the page that priced this
 * card, so the seller can check an auto-price without leaving the queue. The
 * row's market comes from the rule that priced it (`strategy-price.js`); the URL
 * comes from the same helpers the card desk's market pills use, in the same
 * order: the stored match, then the server's redirect, then a market search.
 */

import {
  cardtraderPublicUrl,
  fetchCardmarketMatches,
  fetchCardmarketRedirect,
  fetchCardtraderRedirect,
  fetchTcgplayerRedirect,
  tcgplayerSearchHref,
} from '@market/api.js';
import { publicGamePath } from '@market/game.js';
import { cardmarketSearchUrl } from '@market/identity.js';

// The row's reference market and URL checks are pure logic and live with the
// pricing rules so `node --test` can load them without the API layer.
import { isSafeMarketUrl, marketCard, marketRefForRow } from './strategy-price.js';

export { marketRefForRow };

/** The external page of one market for one card, in that market's own fallback order. */
async function sourceUrl(card, source, gameId) {
  const opts = gameId ? { game: gameId } : {};
  if (source === 'pokoin') {
    const path = `/marketplace/en/cards/${card.id}`;
    return publicGamePath(path, gameId) || path;
  }
  if (source === 'cardtrader') {
    return cardtraderPublicUrl(card) || await fetchCardtraderRedirect(card, opts).catch(() => '');
  }
  if (source === 'tcgplayer') {
    return (await fetchTcgplayerRedirect(card, opts).catch(() => '')) || tcgplayerSearchHref(card) || '';
  }
  // Cardmarket, its guide and its scanned offers: the stored product first, so a
  // known match opens straight away; the redirect, then a search of the market.
  const found = await fetchCardmarketMatches(card, opts).catch(() => null);
  return found?.primary
    || (await fetchCardmarketRedirect(card, opts).catch(() => ''))
    || cardmarketSearchUrl(card, gameId);
}

/**
 * Opens the market that priced a card in a new tab. Resolves whether a page was
 * found, so the desk can say so when there is none.
 */
export async function openCardMarketSource(card, source = 'cardmarket', gameId = 'pokemon') {
  const one = marketCard(card);
  if (!one) return false;
  let url = '';
  try {
    url = await sourceUrl(one, source, gameId);
  } catch (_) {
    url = '';
  }
  if (!isSafeMarketUrl(url)) return false;
  window.open(url, '_blank', 'noopener,noreferrer');
  return true;
}
