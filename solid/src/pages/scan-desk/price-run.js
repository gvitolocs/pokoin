/**
 * The Scan desk pricing run: one row at a time, never one run at a time.
 *
 * A row's default suggested price comes first from cards currently for sale in
 * the latest day's CardTrader daily dump (`loadMarket`), then falls back to
 * Pokoin trends (facet trend slices via `loadSlices`, Cardmarket guide trend,
 * TCGplayer market, other sellers' cheapest Pokoin listing), else the
 * documented €10,000 fallback, so no active row reaches the upload without one.
 * Each row is claimed on its own (`scan-desk/price-requests.js`) and is asked
 * for one printing shape, so a new scan, another row's save or a batch change
 * never cancels a lookup that is already in flight.
 *
 * A suggestion is written only after the live row has been re-read: a row that
 * changed printing or facets, stopped being active, or got a manual price in the
 * meantime is not overwritten, and its claim is dropped rather than left behind.
 *
 * The desk hands this module the primitives it owns (`loadMarket`, `loadSlices`,
 * `loadCheapest`, `save`, `retry`) and the row store; everything else — what to
 * ask for, when a row is stale, which rung of the price chain applies — lives
 * here and is tested without a browser.
 */

// Relative, not @market: node --test loads this module without Vite's alias.
import {
  facetSignature,
  priceFieldCommit,
  scanFacets,
  scanFallbackPricePkn,
  suggestPriceFromActiveMarket,
  suggestPriceFromSlices,
  suggestTrendFallbackFromComp,
} from '../../../../market/src/scan-pricing.js';
import { claimRows, dropRows, isAskable, markSettled } from './price-requests.js';

/** Rows one run works on, and sold-comps reads it keeps in flight. */
export const PRICE_RUN_LIMIT = 12;
export const SLICES_CONCURRENCY = 4;

/**
 * Whether this row is the price pipeline's business right now.
 *
 * A seller who clicked into the price box owns that *shape*'s price: a new
 * printing, condition or language is new intent and is priced again. A row that
 * already has a suggestion for another shape is re-priced, a manual price of its
 * own is never touched, and a row inside its give-up cool-down waits.
 */
export function rowNeedsPrice(row, { books, touched, signatureOf = facetSignature }) {
  if (!row.cardId) return false;
  // A row that is not on the listing any more has no price to suggest.
  if (row.status && row.status !== 'active') return false;
  const signature = signatureOf(row);
  if (touched.get(row.id) === signature) return false;
  if (!isAskable(row, books)) return false;
  if (row.pricePkn == null) return true;
  return row.priceSuggested === true && books.suggestedFor.get(row.id) !== signature;
}

/** The rows this run claims, in queue order, at most `limit`. */
export function selectPriceRows(rows, {
  books,
  touched,
  signatureOf = facetSignature,
  limit = PRICE_RUN_LIMIT,
} = {}) {
  const want = [];
  for (const row of rows) {
    if (!rowNeedsPrice(row, { books, touched, signatureOf })) continue;
    want.push(row);
    if (want.length >= limit) break;
  }
  return want;
}

/**
 * Is the live row still the row this suggestion was computed for? A row that
 * changed printing or facets, stopped being active or vanished is stale, and its
 * price must never be written onto it: that is how one printing's price landed
 * on another and silenced the "Needs a price" blocker. Qty is not a facet.
 */
export function staleSuggestion(claimed, live, signatureOf = facetSignature) {
  if (!live || live.id !== claimed.id) return true;
  if (live.status !== 'active') return true;
  return signatureOf(claimed) !== signatureOf(live);
}

/** A row with a price the seller typed themselves is theirs, not the pipeline's. */
export function acceptsSuggestion(live) {
  return live.pricePkn == null || live.priceSuggested === true;
}

/**
 * The patch that stores the default price, decided from the *live* row and never
 * from the claim-time snapshot: an empty price is filled only if it is still
 * empty (`onlyIfEmptyPrice`, kept nested in `patch` for the server), a suggestion
 * for this same shape is replaced.
 */
export function suggestionPatch(live, pkn) {
  const patch = { pricePkn: Math.round(pkn), priceSuggested: true };
  if (live.pricePkn == null) patch.onlyIfEmptyPrice = true;
  return patch;
}

/**
 * What leaving the desk price field means, adding the one thing
 * `priceFieldCommit` cannot see: whether the seller typed in it at all. A field
 * whose text nobody edited is not a new price — the reactive row can repaint
 * it, and a suggestion left alone stays a suggestion (`default`, never `set`).
 * An emptied field always gives the price back to the default, whether it held
 * a manual number or a suggestion.
 */
export function priceFieldBlur(row, raw, currency, dirty) {
  const commit = priceFieldCommit(row, raw, currency);
  if (commit.action !== 'set') return commit;
  const same = Number(commit.pricePkn) === Number(row.pricePkn);
  // A field nobody typed in is not the seller writing a price: never save what
  // they did not write, and keep a suggestion a suggestion.
  if (!dirty) return row.priceSuggested ? { action: 'default' } : { action: same ? 'keep' : 'restore' };
  // Only a *different* number makes the price manual; re-typing the suggestion
  // unchanged is the same price, shown the same way.
  return same && row.priceSuggested ? { action: 'keep' } : commit;
}

/**
 * Price `rows` (already selected by `selectPriceRows`); claims them first.
 * Returns a promise that settles when every row has an outcome, so tests can
 * await a whole run.
 *
 * `deps`: `books`, `liveRow(id)`, `loadSlices(cardId)` → `{ ok, slices }` and
 * `loadCheapest(ids)` → `{ [cardId]: pkn }` (both cached by the caller; a
 * printing missing from the cheapest answer is "no listing", which is also what
 * a failed read must produce), `save(row, patch)` (truthy only once the server
 * took it), `retry(rows)`, `rememberDefault(rowId, signature, pkn)`.
 */
export function startPriceRun(rows, deps) {
  if (!rows.length) return Promise.resolve();
  const signatureOf = deps.signatureOf || facetSignature;
  const facetsOf = deps.facetsOf || scanFacets;
  const decided = new Set();

  /** The row has its price, or is asked again after a backoff. */
  const settle = (row, ok) => {
    if (decided.has(row.id)) return;
    decided.add(row.id);
    if (!markSettled(deps.books, row, ok)) deps.retry([row]);
  };
  /** The desk no longer owns this row: release it quietly, no retry, no banner. */
  const drop = (row) => {
    if (decided.has(row.id)) return;
    decided.add(row.id);
    dropRows(deps.books, [row]);
  };

  /** Re-read the row, then store `pkn` as its default price if it is still the row we asked about. */
  const write = (row, pkn) => {
    const signature = signatureOf(row);
    const price = Math.round(pkn);
    const current = deps.liveRow(row.id);
    if (staleSuggestion(row, current, signatureOf)) {
      drop(row);
      return undefined;
    }
    if (!acceptsSuggestion(current)) {
      // A manual price appeared while the lookup ran: it wins, the row is done.
      settle(row, true);
      return undefined;
    }
    if (current.priceSuggested === true && Number(current.pricePkn) === price) {
      // Already the price the server holds: saving it again would only churn.
      deps.rememberDefault?.(row.id, signature, price);
      settle(row, true);
      return undefined;
    }
    const patch = suggestionPatch(current, price);
    return Promise.resolve(deps.save(row, patch)).then((ok) => {
      if (ok === true) deps.rememberDefault?.(row.id, signature, patch.pricePkn);
      // A save that failed on a row the desk no longer owns is not transient.
      if (ok !== true && staleSuggestion(row, deps.liveRow(row.id), signatureOf)) drop(row);
      else settle(row, ok === true);
      return ok === true;
    });
  };

  claimRows(rows, deps.books);
  const claimed = [...rows];

  const run = async () => {
    const gameOf = typeof deps.gameOf === 'function' ? deps.gameOf : () => '';
    const compKeyOf = typeof deps.compKeyOf === 'function' ? deps.compKeyOf : (row) => String(row.cardId);
    const sliceKey = (row) => {
      const g = gameOf(row);
      const id = String(row.cardId);
      return g ? `${g}:${id}` : id;
    };

    const writes = [];
    const marketComps = new Map();
    let needTrendFallback = claimed;

    // Step 1: Currently-for-sale active listings from the latest day's
    // CardTrader daily dump (grouped per TCG so every game hits its own catalog).
    if (typeof deps.loadMarket === 'function') {
      needTrendFallback = [];
      const marketByGame = new Map();
      for (const row of claimed) {
        const g = gameOf(row) || '';
        if (!marketByGame.has(g)) marketByGame.set(g, []);
        marketByGame.get(g).push(row);
      }
      for (const [g, groupRows] of marketByGame.entries()) {
        let answer = null;
        try {
          answer = await deps.loadMarket(groupRows, g);
        } catch (_) {
          answer = { ok: false, prices: null };
        }
        if (!answer || answer.ok !== true || !answer.prices || typeof answer.prices !== 'object') {
          for (const row of groupRows) {
            if (!decided.has(row.id)) settle(row, false);
          }
          continue;
        }
        for (const row of groupRows) {
          if (decided.has(row.id)) continue;
          const comp = answer.prices[compKeyOf(row)] || answer.prices[String(row.cardId)] || null;
          marketComps.set(row.id, comp);
          const activePkn = suggestPriceFromActiveMarket(comp, facetsOf(row));
          if (activePkn > 0) writes.push(write(row, activePkn));
          else needTrendFallback.push(row);
        }
      }
    }

    if (!needTrendFallback.length) return Promise.all(writes);

    // Step 2: Pokoin trend fallback — facet trend slices (read once per
    // (game, printing), four at a time), then Cardmarket/TCGplayer trend and
    // other sellers' cheapest Pokoin listing.
    const slices = new Map();
    const todo = [];
    const seenSlice = new Set();
    for (const row of needTrendFallback) {
      const k = sliceKey(row);
      if (seenSlice.has(k)) continue;
      seenSlice.add(k);
      todo.push({ key: k, id: String(row.cardId), row });
    }
    await Promise.all(Array.from({ length: Math.min(SLICES_CONCURRENCY, todo.length) }, async () => {
      while (todo.length) {
        const one = todo.shift();
        try {
          slices.set(one.key, await deps.loadSlices(one.id, one.row));
        } catch (_) {
          slices.set(one.key, { ok: false, slices: [] });
        }
      }
    }));

    const noTrend = [];
    const hadMarket = typeof deps.loadMarket === 'function';
    for (const row of needTrendFallback) {
      if (decided.has(row.id)) continue;
      const entry = slices.get(sliceKey(row));
      const facets = facetsOf(row);
      const slicesOk = Boolean(entry && entry.ok === true && Array.isArray(entry.slices));
      if (!slicesOk && !hadMarket) {
        // A failed comps read is not "no comps": the row is asked again.
        settle(row, false);
        continue;
      }
      const slicePkn = slicesOk ? suggestPriceFromSlices(entry.slices, facets) : null;
      if (slicePkn > 0) {
        writes.push(write(row, slicePkn));
        continue;
      }
      const compTrendPkn = suggestTrendFallbackFromComp(marketComps.get(row.id), facets);
      if (compTrendPkn > 0) {
        writes.push(write(row, compTrendPkn));
        continue;
      }
      const listed = marketComps.get(row.id) || {};
      const cheapestListed = Number(listed.ctCheapestPkn || listed.ctMatchedPkn || listed.pokoinCheapestPkn);
      if (Number.isFinite(cheapestListed) && cheapestListed > 0) {
        writes.push(write(row, cheapestListed));
        continue;
      }
      if (!slicesOk) {
        settle(row, false);
        continue;
      }
      noTrend.push(row);
    }

    if (!noTrend.length) return Promise.all(writes);
    // When `loadMarket` already checked `pokoinCheapestPkn` (excluding the
    // seller's own listings), do not fall back to `marketplace-card-cheapest-price`
    // which includes the seller's own listings across unrelated facets.
    if (hadMarket) {
      for (const row of noTrend) {
        if (decided.has(row.id)) continue;
        writes.push(write(row, scanFallbackPricePkn()));
      }
      return Promise.all(writes);
    }
    // Legacy callers without `loadMarket`: cheapest listed price, then €10,000.
    const byGame = new Map();
    for (const row of noTrend) {
      const g = gameOf(row) || '';
      if (!byGame.has(g)) byGame.set(g, []);
      byGame.get(g).push(row);
    }
    for (const [g, groupRows] of byGame.entries()) {
      let listed = {};
      try {
        const ids = [...new Set(groupRows.map((row) => String(row.cardId)))];
        listed = (await (g ? deps.loadCheapest(ids, g) : deps.loadCheapest(ids))) || {};
      } catch (_) {
        listed = {};
      }
      for (const row of groupRows) {
        if (decided.has(row.id)) continue;
        const value = Number(listed[String(row.cardId)]);
        writes.push(write(row, value > 0 ? value : scanFallbackPricePkn()));
      }
    }
    return Promise.all(writes);
  };

  return run().catch(() => {
    // Nothing above may leave a row claimed without an outcome.
    for (const row of claimed) if (!decided.has(row.id)) settle(row, false);
  });
}
