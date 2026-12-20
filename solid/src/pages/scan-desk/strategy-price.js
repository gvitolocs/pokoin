/**
 * Live strategy pricing on the Scan desk: what a row's picked pricing rule is,
 * whether the desk may write its price, and what that rule says about one
 * market comp. The same rules run on the server (`pokoin_external::pricing`);
 * this is the desk's copy of them so a row is priced while the seller picks the
 * rule, before any submit (docs/PRICING.md, "Pricer").
 *
 * Nothing here touches the network or the DOM: the desk owns its rows, and a
 * row's price is only ever written after the desk has re-read the live row.
 */

// Relative, not @market: node --test loads this module without Vite's alias.
import {
  matchKey,
  normalizeStrategy,
  priceMarketName,
  strategyComp,
  strategyTarget,
  strategyZeroOnly,
} from '../../../../market/src/pricer.js';
import { priceGame } from '../../../../market/src/inventory-price.js';
import { effectiveRowPricing } from './pricing.js';

/** The label of the Cardmarket link on a row priced by no rule. */
const CARDMARKET_SHORT = 'CM';

const strategyById = (strategies, id) => (strategies || []).find((entry) => String(entry?.id) === String(id)) || null;

/**
 * The rule that prices this row: the strategy it names, or the strategy of the
 * pricing group it names — the batch's choice when the row has none of its own.
 * Null for a row on `Suggested` (no choice) or `None`, and for a choice whose
 * strategy or group is gone.
 */
export function resolveRowStrategy(row, defaults, pricingData) {
  const choice = effectiveRowPricing(row, defaults);
  if (!choice) return null;
  const strategies = Array.isArray(pricingData?.strategies) ? pricingData.strategies : [];
  if (choice.groupId) {
    const groups = Array.isArray(pricingData?.groups) ? pricingData.groups : [];
    const group = groups.find((entry) => String(entry?.id) === String(choice.groupId));
    return group?.strategyId ? strategyById(strategies, group.strategyId) : null;
  }
  return choice.strategyId ? strategyById(strategies, choice.strategyId) : null;
}

/** The rule's own choice, as the desk's select states it: what prices the row at submit. */
function rowChoiceKey(row, defaults) {
  const choice = effectiveRowPricing(row, defaults);
  if (!choice) return '';
  return choice.groupId ? `group:${choice.groupId}` : `strategy:${choice.strategyId}`;
}

/**
 * The row's pricing choice and every rule parameter that decides its price, as
 * one stable string. A different strategy, an edited rule or a re-saved group is
 * a different key, so the desk never keeps a price computed for another rule; an
 * unchanged rule keeps its price and asks the market again for nothing.
 */
export function rowStrategyKey(row, defaults, pricingData) {
  const key = rowChoiceKey(row, defaults);
  if (!key) return '';
  const rowGame = priceGame(row, defaults?.game || '');
  const strategy = resolveRowStrategy(row, defaults, pricingData);
  // A choice whose strategy or group is gone has no rule to read: the key still
  // says what the row picked, so switching away from it is seen as a change.
  if (!strategy) return `${key}#gone`;
  const rule = normalizeStrategy(strategy);
  return [
    key,
    ...(rowGame ? [`game:${rowGame}`] : []),
    rule.id,
    rule.source,
    rule.basis,
    rule.zeroOnly ? `zero:${rule.zeroSeller}` : 'any',
    matchKey(rule.match),
    rule.feeExclusive ? 'net' : 'gross',
    rule.action,
    rule.amountPct,
    rule.amountPkn,
    rule.rounding,
    rule.minPkn,
    strategy.updatedAt ?? '',
  ].join('~');
}

/**
 * Whether the desk may price this row from its rule: an active row with a
 * printing, whose price is empty or the desk's own. A price the seller typed is
 * theirs and is never read, overwritten or cleared by a strategy run.
 */
export function isStrategyPricedRow(row) {
  if (row?.status !== 'active' || !row.cardId) return false;
  return row.pricePkn == null || row.priceSuggested === true;
}

/** Does the row still hold the number a strategy run wrote it, or its emptiness? */
export function rowHoldsStrategyPrice(row, pkn) {
  if (pkn == null) return row?.pricePkn == null;
  return Number(row?.pricePkn) === Number(pkn) && row?.priceSuggested === true;
}

/**
 * Whether a live strategy run may skip this row: either the exact same
 * `(signature, key)` request is currently in flight, or it was the last rule
 * applied to this row and the row still holds that price. Switching A → B → A
 * (or NM → LP → NM) always re-runs because `written` records B (or LP).
 */
export function shouldSkipStrategyRow(row, { signature, key, ask, inFlight, written }) {
  if (inFlight?.has(ask)) return true;
  if (!written || written.key !== key || written.signature !== signature) return false;
  return rowHoldsStrategyPrice(row, written.pkn);
}

/** Which of a comp's `sourceStatus` entries says how fresh the rule's start point is
 * (server: `pricing::source_status_key`). A CardTrader offer rule has none. */
function sourceStatusKey(rule) {
  if (rule.source === 'cardtrader' || rule.source === 'pokoin') {
    return rule.basis === 'sold' ? `${rule.source}Sold` : '';
  }
  return rule.source === 'cardmarket' || rule.source === 'cardmarketoffers' || rule.source === 'tcgplayer'
    ? rule.source
    : '';
}

/**
 * Why the rule found no number for this row, in the seller's words (the same
 * wording as the post-submit note, `noPriceReason`, and the server's
 * `pricing::no_number_reason`): the market, not the setting behind it.
 */
export function strategyMissReason(comp, strategy) {
  const rule = normalizeStrategy(strategy);
  if (strategyZeroOnly(rule)) {
    return rule.zeroSeller === 'normal'
      ? 'no normal Zero offer for this card'
      : 'no Zero offer for this card';
  }
  const market = priceMarketName(rule.source);
  if (!market) return '';
  const status = comp?.sourceStatus?.[sourceStatusKey(rule)];
  if (status === 'unavailable') return `${market} data is not available right now`;
  if (status === 'unconfigured') return `${market} is not set up`;
  if (rule.source === 'cardmarketoffers' && rule.basis === 'pro') {
    return 'No Cardmarket pro seller data';
  }
  return `${market} has no price for this card`;
}

/**
 * When a Cardmarket Pro sellers strategy finds no pro offer for a row,
 * compute the two fallback options using the same rule (match toggles,
 * action, rounding, floor) against already-loaded comps:
 *   1. CardTrader Pro offers
 *   2. Cardmarket Private offers
 * Returns null if the row's strategy is not Cardmarket Pro or if it already has a price.
 */
/**
 * True when `comp` already carries fresh Cardmarket seller-offer data from our
 * daily/weekly/monthly DB dump (or an earlier live probe). The backend only
 * populates `sources.cardmarketoffers` when fresh rows exist in Postgres, so
 * seeing `asOf` (or any pro/private bucket) means a missing facet genuinely has
 * zero Cardmarket listings — never a reason to re-scrape Cardmarket live.
 */
export function hasFreshCardmarketOffers(comp) {
  const cm = comp?.sources?.cardmarketoffers;
  if (!cm || typeof cm !== 'object') return false;
  if (typeof cm.asOf === 'string' && cm.asOf.trim().length > 0) return true;
  return Boolean(
    (cm.pro && Object.keys(cm.pro).length > 0)
    || (cm.private && Object.keys(cm.private).length > 0),
  );
}

/**
 * True when `comp` already carries a daily (today UTC) Cardmarket seller-offer
 * observation from Postgres. Cards missing today's observation are eligible for
 * non-blocking load-balanced hub prefetch for all users (normal, tester, Silver).
 */
export function hasDailyCardmarketOffers(comp, todayUtc = new Date().toISOString().slice(0, 10)) {
  const asOf = comp?.sources?.cardmarketoffers?.asOf;
  if (typeof asOf !== 'string') return false;
  const day = asOf.trim().slice(0, 10);
  return day.length === 10 && day >= todayUtc;
}

/**
 * True only when a `cardmarketoffers` strategy has no matching price AND our
 * DB does not yet hold fresh Cardmarket offer data for this card.
 */
export function needsLiveCardmarketFetch(comp, strategy) {
  if (!comp || !strategy) return false;
  const norm = normalizeStrategy(strategy);
  if (norm.source !== 'cardmarketoffers') return false;
  if (strategyComp(comp, strategy) != null) return false;
  return !hasFreshCardmarketOffers(comp);
}

export function cmProFallbackOptions(row, comp, strategy) {
  if (!row?.cardId || !strategy) return null;
  const rule = normalizeStrategy(strategy);
  if (rule.source !== 'cardmarketoffers' || rule.basis !== 'pro') return null;
  const primary = evaluateStrategyPrice(row, comp, rule);
  if (primary.ok) return null;
  const ctPro = evaluateStrategyPrice(row, comp, {
    ...rule,
    source: 'cardtrader',
    basis: 'offers',
    zeroOnly: false,
  });
  const cmPrivate = evaluateStrategyPrice(row, comp, {
    ...rule,
    source: 'cardmarketoffers',
    basis: 'private',
  });
  return {
    message: 'No Cardmarket Pro seller data for this copy.',
    options: [
      {
        id: 'cardtrader-pro',
        title: 'Use CardTrader Pro',
        subtitle: 'Cheapest CardTrader Pro offer with the same rule',
        pricePkn: ctPro.ok ? ctPro.pricePkn : null,
        available: ctPro.ok,
      },
      {
        id: 'cardmarket-private',
        title: 'Use Cardmarket Private',
        subtitle: 'Cheapest Cardmarket private offer with the same rule',
        pricePkn: cmPrivate.ok ? cmPrivate.pricePkn : null,
        available: cmPrivate.ok,
      },
    ],
  };
}

/**
 * What the rule says about one market comp: the price in PKN, or no price and
 * the reason. A row that lost its printing while the comps were on their way
 * gets no price and says nothing — the desk leaves it for the next run.
 */
export function evaluateStrategyPrice(row, comp, strategy) {
  if (!row?.cardId) return { ok: false, pricePkn: null, reason: '' };
  const target = strategyTarget(strategyComp(comp, strategy), strategy);
  if (target != null && target > 0) return { ok: true, pricePkn: Math.round(target), reason: '' };
  return { ok: false, pricePkn: null, reason: strategyMissReason(comp, strategy) };
}

/** The reference market a rule prices from: `{ market, source, label, zeroOnly }`. */
export function strategyMarketRef(strategy) {
  const rule = normalizeStrategy(strategy);
  const market = priceMarketName(rule.source);
  return {
    market,
    source: rule.source,
    zeroOnly: rule.zeroOnly,
    zeroSeller: rule.zeroOnly ? rule.zeroSeller : null,
    label: rule.zeroOnly ? `${market} Zero · ${rule.zeroSeller}` : market,
  };
}

/**
 * The row's reference market: the market its rule priced it from, or Cardmarket
 * while it waits for the desk's own suggestion. `{ source, label, market, title }`
 * — what the row's link shows and opens (`scan-desk/market-link.js`), `label` the
 * compact one for a tile and `market` the full name for a sentence. Null for a row
 * with no printing yet: no market has a page for a card nobody picked.
 */
export function marketRefForRow(row, defaults, pricingData) {
  if (!row?.cardId) return null;
  const strategy = resolveRowStrategy(row, defaults, pricingData);
  if (strategy) {
    const ref = strategyMarketRef(strategy);
    return { source: ref.source, label: ref.label, market: ref.market, title: `Open on ${ref.label} to verify price` };
  }
  return {
    source: 'cardmarket',
    label: CARDMARKET_SHORT,
    market: priceMarketName('cardmarket'),
    title: 'Open on Cardmarket to verify price',
  };
}

/** Does this row's rule read CardTrader Zero sellers only? (its comps must come from a Zero read.) */
export function rowStrategyZeroOnly(row, defaults, pricingData) {
  return strategyZeroOnly(resolveRowStrategy(row, defaults, pricingData));
}

/**
 * A scan row shaped for the market redirect and search helpers. On a Scan desk
 * row `id` is the scan-item UUID while `cardId` is the public printing id;
 * never leak a scan-item UUID into market redirect calls or card routes.
 */
export function marketCard(card) {
  if (!card || typeof card !== 'object') return null;
  const raw = 'cardId' in card ? card.cardId : (card.card_id || card.id);
  const id = String(raw || '').trim();
  if (!id) return null;
  return {
    ...card,
    id,
    name: card.name || card.cardName || '',
    number: card.number || card.collectorNumber || '',
  };
}

/** Only open HTTPS external pages or same-origin marketplace card routes. */
export function isSafeMarketUrl(url) {
  return typeof url === 'string' && /^(https:\/\/|\/marketplace\/)/.test(url);
}

/**
 * Preview the combined PKN total for a set of selected ScanDesk rows under one
 * candidate strategy, using already-loaded comps. Typed manual prices stay kept
 * (matching what applying the strategy actually produces); quantities multiply
 * each row's price just like `batchValue`.
 */
export function previewSelectedTotal(rows, strategy, compOf) {
  let totalPkn = 0;
  let pricedRows = 0;
  let unpricedRows = 0;
  let pendingRows = 0;
  let totalRows = 0;
  if (!strategy) return { totalPkn, pricedRows, unpricedRows, pendingRows, totalRows };
  for (const row of rows || []) {
    if (!row || row.status !== 'active') continue;
    totalRows += 1;
    const qty = Math.max(1, Math.trunc(Number(row.quantity)) || 1);
    if (!isStrategyPricedRow(row)) {
      const manual = Number(row.pricePkn);
      if (Number.isFinite(manual) && manual > 0) {
        totalPkn += manual * qty;
        pricedRows += 1;
      } else {
        unpricedRows += 1;
      }
      continue;
    }
    if (!row.cardId) {
      unpricedRows += 1;
      continue;
    }
    const comp = typeof compOf === 'function' ? compOf(row) : null;
    if (comp === undefined) {
      pendingRows += 1;
      continue;
    }
    const res = evaluateStrategyPrice(row, comp, strategy);
    if (res.ok && Number.isFinite(Number(res.pricePkn)) && Number(res.pricePkn) > 0) {
      totalPkn += Number(res.pricePkn) * qty;
      pricedRows += 1;
    } else {
      unpricedRows += 1;
    }
  }
  return { totalPkn, pricedRows, unpricedRows, pendingRows, totalRows };
}
