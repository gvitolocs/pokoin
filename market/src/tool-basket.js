/**
 * The lines an agent or the CLI put in `/app/basket`: `#<listing id>x<copies>,…`, read out of the address fragment. Shape
 * rules only — a listing the person can actually be shown is a Pokoin listing, and checkout decrements one by its uuid
 * (market/src/cart-offer.js), so anything else is left out and counted rather than guessed at.
 */

/** More than this is not a basket somebody prepared for a person to check. */
export const BASKET_MAX = 50;

/** The id `GET /api/marketplace-listings?id=` answers for. */
const LISTING_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

/** A CardTrader offer the card page shows: sold there, so it is never a line of this basket. */
const CARD_PAGE_ID = /^cardtrader:live:\d+$/i;

/**
 * `{ lines: [{ id, copies }], unread, onCardPage }` in the order they came, repeats of one listing merged into the first
 * of them. `unread` counts what was dropped, so the page can say how much of the basket it could not read;
 * `onCardPage` counts the cards that are sold on their card page instead, which is a different thing to say.
 */
export function basketLines(hash) {
  const text = String(hash || '').replace(/^#/, '');
  const byId = new Map();
  const cardPage = new Set();
  let unread = 0;
  for (const part of text.split(',')) {
    if (!part.trim()) continue;
    const at = part.lastIndexOf('x');
    const id = (at < 0 ? part : part.slice(0, at)).trim().toLowerCase();
    const copies = at < 0 ? NaN : Number(part.slice(at + 1));
    if (CARD_PAGE_ID.test(id)) {
      cardPage.add(id);
      continue;
    }
    if (!LISTING_ID.test(id) || !Number.isInteger(copies) || copies < 1 || copies > 99) {
      unread += 1;
      continue;
    }
    const kept = byId.get(id);
    if (kept) kept.copies = Math.min(99, kept.copies + copies);
    else byId.set(id, { id, copies });
  }
  const lines = [...byId.values()];
  if (lines.length > BASKET_MAX) {
    unread += lines.length - BASKET_MAX;
    lines.length = BASKET_MAX;
  }
  return { lines, unread, onCardPage: cardPage.size };
}

/** `ok`, `few`, `gone`: what the live offer says about the copies this line asked for. */
export function lineState(offer, copies) {
  if (!offer) return 'gone';
  const left = Math.trunc(Number(offer.quantityAvailable));
  // Without a count there is nothing to check, so the line cannot be bought either.
  if (!Number.isFinite(left) || (offer.status || 'active') !== 'active' || left < 1) return 'gone';
  return left < copies ? 'few' : 'ok';
}

/** Copies that would really go in the cart: none of a gone line, at most what the seller still has. */
export function copiesBought(offer, copies) {
  if (lineState(offer, copies) === 'gone') return 0;
  return Math.min(copies, Math.trunc(Number(offer.quantityAvailable)));
}

/** PKN of everything still buyable, at the copies the cart would take. */
export function basketTotalPkn(rows) {
  return (rows || []).reduce((sum, row) => {
    const price = Number(row.offer?.pricePkn) || 0;
    return sum + Math.round(price * copiesBought(row.offer, row.copies));
  }, 0);
}
