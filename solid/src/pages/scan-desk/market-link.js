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
import { cardmarketSearchUrl } from '@market/identity.js';

// The row's reference market is pure logic and lives with the pricing rules so
// `node --test` can load it without the API layer.
import { marketRefForRow } from './strategy-price.js';

export { marketRefForRow };

/** A scan row as the market helpers read a card: their own field names. */
function marketCard(card) {
  const id = String(card?.id || card?.cardId || card?.card_id || '');
  if (!id) return null;
  return {
    ...card,
    id,
    name: card.name || card.cardName || '',
    number: card.number || card.collectorNumber || '',
  };
}

/** The external page of one market for one card, in that market's own fallback order. */
async function sourceUrl(card, source, gameId) {
  if (source === 'pokoin') return `/marketplace/en/cards/${card.id}`;
  if (source === 'cardtrader') {
    return cardtraderPublicUrl(card) || await fetchCardtraderRedirect(card).catch(() => '');
  }
  if (source === 'tcgplayer') {
    return (await fetchTcgplayerRedirect(card).catch(() => '')) || tcgplayerSearchHref(card) || '';
  }
  // Cardmarket, its guide and its scanned offers: the stored product first, so a
  // known match opens straight away; the redirect, then a search of the market.
  const found = await fetchCardmarketMatches(card).catch(() => null);
  return found?.primary
    || (await fetchCardmarketRedirect(card).catch(() => ''))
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
  if (!url) return false;
  window.open(url, '_blank', 'noopener,noreferrer');
  return true;
}
