import assert from 'node:assert/strict';
import test from 'node:test';

import {
  cmProFallbackOptions,
  evaluateStrategyPrice,
  hasDailyCardmarketOffers,
  hasFreshCardmarketOffers,
  needsLiveCardmarketFetch,
  isSafeMarketUrl,
  isStrategyPricedRow,
  marketCard,
  marketRefForRow,
  previewSelectedTotal,
  resolveRowStrategy,
  rowHoldsStrategyPrice,
  rowStrategyKey,
  rowStrategyZeroOnly,
  shouldSkipStrategyRow,
  strategyMarketRef,
} from './strategy-price.js';

const ANY = { condition: false, language: false, finish: false, firstEdition: false };

const offers = { id: 'ct', name: 'Under the cheapest offer', source: 'cardtrader', basis: 'offers', action: 'undercut', amountPct: 10, match: ANY };
const zeroOnly = { id: 'zero', name: 'Zero sellers', source: 'cardtrader', basis: 'offers', zeroOnly: true, action: 'match', match: ANY };
const zeroNormal = { id: 'zero-n', name: 'Normal Zero sellers', source: 'cardtrader', basis: 'offers', zeroOnly: true, zeroSeller: 'normal', action: 'match', match: ANY };
const guide = { id: 'cm', name: 'Follow the guide', source: 'cardmarket', basis: 'trend', action: 'match', match: ANY };
const player = { id: 'tcg', name: 'Market price', source: 'tcgplayer', basis: 'market', action: 'match', match: ANY };

const PRICING = {
  strategies: [offers, zeroOnly, zeroNormal, guide, player],
  groups: [{ id: 'g1', name: 'Graded slabs', strategyId: 'cm' }],
};

const row = (over = {}) => ({
  id: 'r1',
  status: 'active',
  cardId: 'card-1',
  cardName: 'Charizard',
  collectorNumber: '4/102',
  condition: 'NM',
  language: 'EN',
  pricePkn: null,
  priceSuggested: false,
  ...over,
});

/** A price-check answer with one copy of every number a rule can start from. */
const comp = {
  ctMatch: { '': { pkn: 30, grossPkn: 34 } },
  ctMatchZero: { '': { pkn: 20 } },
  soldMedianPkn: 25,
  sources: { cardmarket: { trend: { '': { pkn: 12 } } }, tcgplayer: { market: { '': { pkn: 18 } } } },
  sourceStatus: { cardmarket: 'available', tcgplayer: 'available' },
};

test('a row moves to the number of the strategy it was switched to', () => {
  const batch = { pricingStrategyId: 'ct' };
  const other = { pricingStrategyId: 'cm' };
  // The batch's pick prices every row that named none of its own, and a per-row
  // switch between two strategies is the same change seen from the row.
  const open = row({ pricePkn: 27, priceSuggested: true });
  const from = row({ pricing: { strategyId: 'ct' }, pricePkn: 27, priceSuggested: true });
  const to = row({ pricing: { strategyId: 'cm' }, pricePkn: 27, priceSuggested: true });
  assert.notEqual(rowStrategyKey(open, batch, PRICING), rowStrategyKey(open, other, PRICING));
  assert.notEqual(rowStrategyKey(from, {}, PRICING), rowStrategyKey(to, {}, PRICING));
  // A row that is untouched keeps its key: an unchanged rule asks the market for nothing.
  assert.equal(rowStrategyKey(open, batch, PRICING), rowStrategyKey(open, batch, PRICING));
  // The row's own pick outranks the batch's, so the batch cannot re-key it.
  assert.equal(rowStrategyKey(from, batch, PRICING), rowStrategyKey(from, other, PRICING));

  // The number the first rule wrote, and the one the second rule gives it instead.
  assert.deepEqual(evaluateStrategyPrice(from, comp, offers), { ok: true, pricePkn: 27, reason: '' });
  assert.deepEqual(evaluateStrategyPrice(to, comp, guide), { ok: true, pricePkn: 12, reason: '' });

  // A rule edited away from the price on screen is a different key, so the row is
  // priced again: a saved amount or a re-saved strategy changes it.
  const edited = { ...PRICING, strategies: [{ ...offers, amountPct: 20 }, zeroOnly, guide, player] };
  assert.notEqual(rowStrategyKey(from, batch, PRICING), rowStrategyKey(from, batch, edited));
  const resaved = { ...PRICING, strategies: [offers, zeroOnly, { ...guide, updatedAt: 'later' }, player] };
  const grouped = row({ pricing: { groupId: 'g1' }, pricePkn: 12, priceSuggested: true });
  assert.equal(rowStrategyKey(grouped, batch, PRICING), rowStrategyKey(grouped, batch, PRICING));
  assert.notEqual(rowStrategyKey(grouped, batch, PRICING), rowStrategyKey(grouped, batch, resaved));
});

test('a price the seller typed is left to the seller', () => {
  const typed = row({ pricing: { strategyId: 'ct' }, pricePkn: 40, priceSuggested: false });
  assert.equal(isStrategyPricedRow(typed), false);
  // The desk's own number, an empty field and nothing at all are ours to write.
  assert.equal(isStrategyPricedRow(row({ pricePkn: 27, priceSuggested: true })), true);
  assert.equal(isStrategyPricedRow(row({ pricePkn: null })), true);
  assert.equal(isStrategyPricedRow(row({ pricing: { strategyId: 'ct' }, pricePkn: null })), true);
  // Whether the row names a rule that still exists is a different question, asked
  // of the key; an open row stays open.
  assert.equal(isStrategyPricedRow(row({ pricing: { strategyId: 'nope' } })), true);
  assert.equal(isStrategyPricedRow(row({ cardId: '' })), false);
  assert.equal(isStrategyPricedRow(row({ status: 'removed' })), false);
});

test('a rule that found no number says why, in the market’s words', () => {
  const active = row({ pricing: { strategyId: 'cm' } });
  assert.deepEqual(evaluateStrategyPrice(active, null, guide), {
    ok: false,
    pricePkn: null,
    reason: 'Cardmarket has no price for this card',
  });
  assert.deepEqual(evaluateStrategyPrice(active, { ...comp, sources: {} }, guide), {
    ok: false,
    pricePkn: null,
    reason: 'Cardmarket has no price for this card',
  });
  for (const [status, reason] of [
    ['unavailable', 'Cardmarket data is not available right now'],
    ['unconfigured', 'Cardmarket is not set up'],
    ['empty', 'Cardmarket has no price for this card'],
  ]) {
    assert.equal(
      evaluateStrategyPrice(active, { ...comp, sources: {}, sourceStatus: { cardmarket: status } }, guide).reason,
      reason,
    );
  }
  assert.equal(
    evaluateStrategyPrice(row({ pricing: { strategyId: 'tcg' } }), null, player).reason,
    'TCGplayer has no price for this card',
  );
  assert.equal(
    evaluateStrategyPrice(row({ pricing: { strategyId: 'ct' } }), { ...comp, ctMatch: {} }, offers).reason,
    'CardTrader has no price for this card',
  );
  // A Zero-only rule names what is missing, whatever the source says, and never
  // falls back on the general offer.
  const noZero = { ...comp, ctMatchZero: null, sourceStatus: { cardmarket: 'unavailable' } };
  assert.equal(
    evaluateStrategyPrice(row({ pricing: { strategyId: 'zero' } }), noZero, zeroOnly).reason,
    'no Zero offer for this card',
  );
  assert.equal(evaluateStrategyPrice(row({ pricing: { strategyId: 'zero' } }), comp, zeroOnly).ok, true);
  assert.equal(evaluateStrategyPrice(row({ pricing: { strategyId: 'zero' } }), comp, zeroOnly).pricePkn, 20);
  const compWithNormal = { ...comp, ctMatchZeroNormal: { '': { pkn: 15 } }, ctMatchZeroAll: { '': { pkn: 15 } } };
  assert.equal(evaluateStrategyPrice(row({ pricing: { strategyId: 'zero-n' } }), compWithNormal, zeroNormal).pricePkn, 15);
  assert.equal(
    evaluateStrategyPrice(row({ pricing: { strategyId: 'zero-n' } }), comp, zeroNormal).reason,
    'no normal Zero offer for this card',
  );
  const zeroAll = { id: 'zero-all', name: 'All Zero sellers', source: 'cardtrader', basis: 'offers', zeroOnly: true, zeroSeller: 'all', action: 'match', match: ANY };
  assert.equal(evaluateStrategyPrice(row({ pricing: { strategyId: 'zero-all' } }), compWithNormal, zeroAll).pricePkn, 15);
  assert.equal(strategyMarketRef(zeroAll).label, 'CardTrader Zero · all');
  // A row with no printing is nobody's card to price: it says nothing.
  assert.deepEqual(evaluateStrategyPrice(row({ cardId: '' }), null, guide), { ok: false, pricePkn: null, reason: '' });
});

test('the rule behind a row is its own choice, else the batch’s', () => {
  const batchStrategy = { pricingStrategyId: 'ct' };
  const batchGroup = { pricingGroupId: 'g1' };
  assert.equal(resolveRowStrategy(row({ pricing: { strategyId: 'ct' } }), {}, PRICING).id, 'ct');
  assert.equal(resolveRowStrategy(row({ pricing: { groupId: 'g1' } }), {}, PRICING).id, 'cm');
  // A row choice wins over the batch, whichever kind each one is.
  assert.equal(resolveRowStrategy(row({ pricing: { strategyId: 'tcg' } }), batchStrategy, PRICING).id, 'tcg');
  assert.equal(resolveRowStrategy(row({ pricing: { groupId: 'g1' } }), batchStrategy, PRICING).id, 'cm');
  assert.equal(resolveRowStrategy(row({ pricing: { strategyId: 'zero' } }), batchGroup, PRICING).id, 'zero');
  assert.equal(resolveRowStrategy(row({}), batchGroup, PRICING).id, 'cm');
  assert.equal(resolveRowStrategy(row({}), batchStrategy, PRICING).id, 'ct');
  // `None` and `Suggested` price from no rule.
  assert.equal(resolveRowStrategy(row({ pricing: 'none' }), batchStrategy, PRICING), null);
  assert.equal(resolveRowStrategy(row({ pricing: { none: true } }), batchStrategy, PRICING), null);
  assert.equal(resolveRowStrategy(row({}), {}, PRICING), null);
  // A rule the seller deleted is gone, and the key still shows the pick.
  assert.equal(resolveRowStrategy(row({ pricing: { strategyId: 'gone' } }), {}, PRICING), null);
  const missing = rowStrategyKey(row({ pricing: { strategyId: 'gone' } }), {}, PRICING);
  assert.match(missing, /#gone$/);
  assert.equal(rowStrategyKey(row({ pricing: 'none' }), batchStrategy, PRICING), '');
  assert.equal(rowStrategyKey(row({}), {}, PRICING), '');
  // Only a Zero rule asks for a Zero read.
  assert.equal(rowStrategyZeroOnly(row({ pricing: { strategyId: 'zero' } }), {}, PRICING), true);
  assert.equal(rowStrategyZeroOnly(row({ pricing: { strategyId: 'ct' } }), {}, PRICING), false);
  assert.equal(rowStrategyZeroOnly(row({}), batchStrategy, PRICING), false);
});

test('the row’s link opens the market that priced it', () => {
  const priced = row({ pricing: { strategyId: 'ct' } });
  assert.deepEqual(marketRefForRow(priced, {}, PRICING), {
    source: 'cardtrader',
    label: 'CardTrader',
    market: 'CardTrader',
    title: 'Open on CardTrader to verify price',
  });
  assert.equal(marketRefForRow(row({ pricing: { strategyId: 'zero' } }), {}, PRICING).label, 'CardTrader Zero · pro');
  assert.equal(marketRefForRow(row({ pricing: { strategyId: 'zero-n' } }), {}, PRICING).label, 'CardTrader Zero · normal');
  assert.equal(marketRefForRow(row({ pricing: { strategyId: 'zero' } }), {}, PRICING).source, 'cardtrader');
  assert.equal(marketRefForRow(row({ pricing: { strategyId: 'tcg' } }), {}, PRICING).source, 'tcgplayer');
  // Both Cardmarket settings are Cardmarket, and the compact label is the batch's.
  assert.equal(marketRefForRow(row({ pricing: { groupId: 'g1' } }), {}, PRICING).label, 'Cardmarket');
  // No rule: the row waits for the desk's own suggestion, priced off Cardmarket.
  assert.deepEqual(marketRefForRow(row({}), {}, PRICING), {
    source: 'cardmarket',
    label: 'CM',
    market: 'Cardmarket',
    title: 'Open on Cardmarket to verify price',
  });
  // A deleted rule still shows the market its choice named… nothing: the fallback.
  assert.equal(marketRefForRow(row({ pricing: { strategyId: 'gone' } }), {}, PRICING).label, 'CM');
  assert.equal(marketRefForRow(row({ cardId: '' }), {}, PRICING), null);
});

test('marketCard sends the printing id, never the scan-item UUID', () => {
  const scanRow = row({
    id: '11111111-2222-3333-4444-555555555555',
    cardId: '42100',
    cardName: 'Dark Jolteon',
    collectorNumber: '38/82',
  });
  const mapped = marketCard(scanRow);
  assert.equal(mapped.id, '42100');
  assert.equal(mapped.name, 'Dark Jolteon');
  assert.equal(mapped.number, '38/82');
  // An unmatched scan row has a UUID id and an empty cardId: never leak the UUID.
  assert.equal(marketCard(row({ id: '11111111-2222-3333-4444-555555555555', cardId: '' })), null);
  assert.equal(marketCard(row({ id: '11111111-2222-3333-4444-555555555555', cardId: null })), null);
  // A catalog card without cardId still uses its own printing id.
  assert.equal(marketCard({ id: '98765', name: 'Slugma' }).id, '98765');
  assert.equal(marketCard({ card_id: '54321', name: 'Wartortle' }).id, '54321');
  assert.equal(marketCard(null), null);
});

test('isSafeMarketUrl only allows https links and marketplace card routes', () => {
  assert.equal(isSafeMarketUrl('https://www.cardmarket.com/en/Pokemon/Products/Singles/Team-Rocket/Dark-Jolteon'), true);
  assert.equal(isSafeMarketUrl('https://www.cardtrader.com/en/cards/12345'), true);
  assert.equal(isSafeMarketUrl('/marketplace/en/cards/42100'), true);
  assert.equal(isSafeMarketUrl('javascript:alert(1)'), false);
  assert.equal(isSafeMarketUrl('http://www.cardmarket.com/en/Pokemon'), false);
  assert.equal(isSafeMarketUrl('//evil.example/phish'), false);
  assert.equal(isSafeMarketUrl(''), false);
  assert.equal(isSafeMarketUrl(null), false);
});

test('switching batch defaults changes a row strategy key so stale responses are rejected', () => {
  const inherited = row({});
  const keyA = rowStrategyKey(inherited, { pricingStrategyId: 'ct' }, PRICING);
  const keyB = rowStrategyKey(inherited, { pricingStrategyId: 'cm' }, PRICING);
  const keyNone = rowStrategyKey(inherited, {}, PRICING);
  assert.notEqual(keyA, keyB);
  assert.notEqual(keyA, keyNone);
  assert.notEqual(keyB, keyNone);
});

test('switching batch or row game changes the strategy key so rows re-price against the right game', () => {
  const inherited = row({});
  const pokeKey = rowStrategyKey(inherited, { game: 'pokemon', pricingStrategyId: 'ct' }, PRICING);
  const riftKey = rowStrategyKey(inherited, { game: 'riftbound', pricingStrategyId: 'ct' }, PRICING);
  assert.notEqual(pokeKey, riftKey);
  // A row that carries its own game stays keyed to that game even if batch defaults change.
  const ownGameRow = row({ game: 'pokemon' });
  assert.equal(
    rowStrategyKey(ownGameRow, { game: 'pokemon', pricingStrategyId: 'ct' }, PRICING),
    rowStrategyKey(ownGameRow, { game: 'riftbound', pricingStrategyId: 'ct' }, PRICING),
  );
});

test('an unpriced row in a chunk returns a miss reason without affecting sibling rows', () => {
  const missingRow = row({ id: 'r-miss', cardId: 'card-missing', pricing: { strategyId: 'ct' } });
  const pricedRow = row({ id: 'r-hit', cardId: 'card-1', pricing: { strategyId: 'ct' } });
  const missRes = evaluateStrategyPrice(missingRow, null, offers);
  const hitRes = evaluateStrategyPrice(pricedRow, comp, offers);
  assert.deepEqual(missRes, {
    ok: false,
    pricePkn: null,
    reason: 'CardTrader has no price for this card',
  });
  assert.deepEqual(hitRes, { ok: true, pricePkn: 27, reason: '' });
});


test('shouldSkipStrategyRow re-prices when switching A -> B -> A or NM -> LP -> NM', () => {
  const sigNM = 'card-1|EN|NM|standard|0';
  const sigLP = 'card-1|EN|LP|standard|0';
  const keyA = 'strategy:ct~A';
  const keyB = 'strategy:cm~B';
  const askA = `${sigNM}~${keyA}`;
  const askB = `${sigNM}~${keyB}`;

  // Initial load: nothing in flight, nothing written -> must run.
  const r0 = row({ pricePkn: 2452, priceSuggested: true });
  assert.equal(shouldSkipStrategyRow(r0, { signature: sigNM, key: keyA, ask: askA, inFlight: undefined, written: undefined }), false);

  // While askA is in flight -> skip duplicate run.
  assert.equal(shouldSkipStrategyRow(r0, { signature: sigNM, key: keyA, ask: askA, inFlight: new Set([askA]), written: undefined }), true);

  // After askA finishes and writes 3720 -> skip while row still holds 3720.
  const writtenA = { signature: sigNM, key: keyA, pkn: 3720 };
  const rA = row({ pricePkn: 3720, priceSuggested: true });
  assert.equal(shouldSkipStrategyRow(rA, { signature: sigNM, key: keyA, ask: askA, inFlight: undefined, written: writtenA }), true);

  // Switching to B -> must run even though A was written.
  assert.equal(shouldSkipStrategyRow(rA, { signature: sigNM, key: keyB, ask: askB, inFlight: undefined, written: writtenA }), false);

  // After B finishes and writes 2452, switching BACK to A -> MUST re-run!
  const writtenB = { signature: sigNM, key: keyB, pkn: 2452 };
  const rB = row({ pricePkn: 2452, priceSuggested: true });
  assert.equal(shouldSkipStrategyRow(rB, { signature: sigNM, key: keyA, ask: askA, inFlight: undefined, written: writtenB }), false);

  // Switching condition NM -> LP -> NM on the same strategy -> MUST re-run!
  const writtenLP = { signature: sigLP, key: keyA, pkn: 2100 };
  const rLP = row({ pricePkn: 2100, priceSuggested: true });
  assert.equal(shouldSkipStrategyRow(rLP, { signature: sigNM, key: keyA, ask: askA, inFlight: undefined, written: writtenLP }), false);

  // Same strategy & facet, but row price reverted (e.g. undo) -> MUST re-run!
  const rStale = row({ pricePkn: 1000, priceSuggested: true });
  assert.equal(shouldSkipStrategyRow(rStale, { signature: sigNM, key: keyA, ask: askA, inFlight: undefined, written: writtenA }), false);

  // No-comp write (pkn: null) stays settled when row.pricePkn is null.
  const writtenNone = { signature: sigNM, key: keyB, pkn: null };
  assert.equal(rowHoldsStrategyPrice(row({ pricePkn: null }), null), true);
  assert.equal(shouldSkipStrategyRow(row({ pricePkn: null }), { signature: sigNM, key: keyB, ask: askB, inFlight: undefined, written: writtenNone }), true);
  assert.equal(shouldSkipStrategyRow(rB, { signature: sigNM, key: keyB, ask: askB, inFlight: undefined, written: writtenNone }), false);
});


test('previewSelectedTotal sums quantities, keeps manual prices, and reports partial/pending states', () => {
  const r1 = row({ id: 'r1', cardId: 'c1', quantity: 2, pricePkn: 100, priceSuggested: true });
  const r2 = row({ id: 'r2', cardId: 'c2', quantity: 1, pricePkn: 500, priceSuggested: false }); // manual price kept
  const r3 = row({ id: 'r3', cardId: 'c3', quantity: 1, pricePkn: null, priceSuggested: false }); // no comp
  const r4 = row({ id: 'r4', cardId: 'c4', quantity: 1, pricePkn: null, priceSuggested: false }); // pending (undefined)

  const comps = { c1: comp, c2: comp, c3: null }; // comp under `offers` -> 27 PKN
  const lookup = (r) => (r.cardId in comps ? comps[r.cardId] : undefined);

  // Single card priced with qty=2 -> 27 * 2 = 54
  assert.deepEqual(previewSelectedTotal([r1], offers, lookup), {
    totalPkn: 54,
    pricedRows: 1,
    unpricedRows: 0,
    pendingRows: 0,
    totalRows: 1,
  });

  // Multi-card mix: r1 (54) + r2 manual kept (500) + r3 no comp + r4 pending
  assert.deepEqual(previewSelectedTotal([r1, r2, r3, r4], offers, lookup), {
    totalPkn: 554,
    pricedRows: 2,
    unpricedRows: 1,
    pendingRows: 1,
    totalRows: 4,
  });
});

test('cmProFallbackOptions proposes CardTrader Pro and Cardmarket Private prices when CM Pro is missing', () => {
  const strategy = {
    id: 'st-cm-pro',
    name: 'testcm',
    source: 'cardmarketoffers',
    basis: 'pro',
    match: { condition: true, language: true, finish: true, firstEdition: true },
    action: 'undercut',
    amountPct: 1,
    amountPkn: 0,
    rounding: 'integer',
    minPkn: 2,
  };
  const row = { id: 'r1', cardId: '287244', condition: 'SP', language: 'JP', foilState: 'standard', firstEdition: false };
  const comp = {
    status: 'ok',
    ctMatch: { CLFE: { pkn: 7000, grossPkn: 7000 } },
    sources: {
      cardmarketoffers: {
        pro: {},
        private: { CLFE: { pkn: 5998, grossPkn: 5998 } },
      },
    },
  };
  const fb = cmProFallbackOptions(row, comp, strategy);
  assert.ok(fb);
  assert.equal(fb.options.length, 2);
  assert.equal(fb.options[0].id, 'cardtrader-pro');
  assert.equal(fb.options[0].available, true);
  assert.equal(fb.options[0].pricePkn, 6930);
  assert.equal(fb.options[1].id, 'cardmarket-private');
  assert.equal(fb.options[1].available, true);
  assert.equal(fb.options[1].pricePkn, 5938);

  // When CM Pro DOES exist, no fallback prompt is needed.
  const withPro = {
    ...comp,
    sources: {
      ...comp.sources,
      cardmarketoffers: { ...comp.sources.cardmarketoffers, pro: { CLFE: { pkn: 13996 } } },
    },
  };
  assert.equal(cmProFallbackOptions(row, withPro, strategy), null);
});

test('needsLiveCardmarketFetch: never refetches when fresh DB cardmarketoffers already exist', () => {
  const proStrategy = {
    source: 'cardmarketoffers',
    basis: 'pro',
    action: 'undercut',
    amountPct: 1,
    floorPkn: 2,
    rounding: 'nearest',
    match: { condition: true, language: true, finish: true, firstEdition: true },
  };
  const freshNoProComp = {
    sources: {
      cardmarketoffers: {
        asOf: '2026-12-18',
        private: { CLFE: { pkn: 5998 } },
      },
    },
  };
  assert.equal(hasFreshCardmarketOffers(freshNoProComp), true);
  assert.equal(needsLiveCardmarketFetch(freshNoProComp, proStrategy), false);

  const freshWithProComp = {
    sources: {
      cardmarketoffers: {
        asOf: '2026-12-18',
        pro: { CLFE: { pkn: 2390 } },
      },
    },
  };
  assert.equal(needsLiveCardmarketFetch(freshWithProComp, proStrategy), false);

  const freshOtherFacetComp = {
    sources: {
      cardmarketoffers: {
        asOf: '2026-12-18',
        pro: { '': { pkn: 1000 } },
      },
    },
  };
  assert.equal(needsLiveCardmarketFetch(freshOtherFacetComp, proStrategy), false);

  const coldCardComp = {
    sources: {
      cardtrader: { sold: {} },
    },
    sourceStatus: { cardmarketoffers: 'empty' },
  };
  assert.equal(hasFreshCardmarketOffers(coldCardComp), false);
  assert.equal(needsLiveCardmarketFetch(coldCardComp, proStrategy), true);
  assert.equal(
    needsLiveCardmarketFetch(coldCardComp, { source: 'cardtrader', basis: 'offers' }),
    false,
  );
  assert.equal(needsLiveCardmarketFetch(null, proStrategy), false);
});

test('hasDailyCardmarketOffers: distinguishes today daily DB data from older weekly/cold data', () => {
  assert.equal(hasDailyCardmarketOffers(null, '2026-12-20'), false);
  assert.equal(
    hasDailyCardmarketOffers({ sources: { cardmarketoffers: { asOf: '2026-12-18' } } }, '2026-12-20'),
    false,
  );
  assert.equal(
    hasDailyCardmarketOffers({ sources: { cardmarketoffers: { asOf: '2026-12-20' } } }, '2026-12-20'),
    true,
  );
  assert.equal(
    hasDailyCardmarketOffers({ sources: { cardmarketoffers: { asOf: '2026-12-20T01:00:00Z' } } }, '2026-12-20'),
    true,
  );
});
