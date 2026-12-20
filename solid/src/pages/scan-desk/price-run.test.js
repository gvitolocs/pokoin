import test from 'node:test';
import assert from 'node:assert/strict';

import {
  facetSignature,
  scanFacets,
  scanFallbackPricePkn,
  suggestPriceFromActiveMarket,
  suggestTrendFallbackFromComp,
} from '../../../../market/src/scan-pricing.js';
import { startPriceRun } from './price-run.js';

function makeBooks() {
  return {
    pricesAsked: new Set(),
    suggestedFor: new Map(),
    priceFailures: new Map(),
    retryAt: new Map(),
    signatureOf: facetSignature,
    now: () => 1_700_000_000_000,
  };
}

test('suggestPriceFromActiveMarket prefers all-CT-sellers minimum (net of fee) over Zero-only, pro-only, and sold comps', () => {
  // Marowak Aquapolis 54/147 EN NM Standard:
  // all-sellers non-Zero €8.48 -> 1611 PKN net, Zero-all €14.11 -> 2681 PKN net,
  // pro-only €19.58 -> 3720 PKN net, old sold median 2892 PKN.
  const marowakComp = {
    ctMatchedPkn: 3720,
    ctMatch: { CLFE: { pkn: 3720, grossPkn: 3916, offers: 3 } },
    ctMatchZeroAll: { CLFE: { pkn: 2681, grossPkn: 2822, offers: 4 } },
    ctMatchAll: { CLFE: { pkn: 1611, grossPkn: 1696, offers: 6 } },
    soldMedianPkn: 2892,
    sources: { cardmarket: { trend: { F: { pkn: 846 }, '': { pkn: 846 } } } },
  };
  const facets = scanFacets({ condition: 'NM', language: 'EN', foilState: 'standard' });
  assert.equal(suggestPriceFromActiveMarket(marowakComp, facets), 1611);

  // Older comp without ctMatchAll falls back to ctMatchZeroAll, then ctMatchedPkn.
  const zeroOnlyComp = {
    ctMatchedPkn: 3720,
    ctMatch: { CLFE: { pkn: 3720, grossPkn: 3916, offers: 3 } },
    ctMatchZeroAll: { CLFE: { pkn: 2681, grossPkn: 2822, offers: 4 } },
  };
  assert.equal(suggestPriceFromActiveMarket(zeroOnlyComp, facets), 2681);
  assert.equal(suggestPriceFromActiveMarket({ ctMatchedPkn: 3720 }, facets), 3720);

  // Graded / signed / altered copies never price from raw active asks.
  assert.equal(
    suggestPriceFromActiveMarket(marowakComp, scanFacets({ condition: 'NM', language: 'EN', graded: true })),
    null,
  );
  // Never fall back to wrong-facet ctCheapestPkn.
  assert.equal(
    suggestPriceFromActiveMarket({ ctMatchedPkn: null, ctCheapestPkn: 649 }, facets),
    null,
  );
});

test('suggestTrendFallbackFromComp follows Cardmarket trend -> TCGplayer market -> other Pokoin ask', () => {
  const facets = scanFacets({ condition: 'NM', language: 'EN', foilState: 'standard' });
  assert.equal(
    suggestTrendFallbackFromComp({
      sources: {
        cardmarket: { trend: { F: { pkn: 846 }, '': { pkn: 700 } } },
        tcgplayer: { market: { F: { pkn: 900 } } },
      },
      pokoinCheapestPkn: 649,
    }, facets),
    846,
  );
  assert.equal(
    suggestTrendFallbackFromComp({
      sources: { tcgplayer: { market: { F: { pkn: 900 } } } },
      pokoinCheapestPkn: 649,
    }, facets),
    900,
  );
  assert.equal(
    suggestTrendFallbackFromComp({ pokoinCheapestPkn: 649 }, facets),
    649,
  );
  assert.equal(suggestTrendFallbackFromComp({}, facets), null);
});

test('startPriceRun prices from active daily-dump market first, then Pokoin trends, skipping sold calls when active exists', async () => {
  const rows = [
    { id: 'r1', cardId: '255316', condition: 'NM', language: 'EN', foilState: 'standard', status: 'active', pricePkn: null, game: 'pokemon' },
    { id: 'r2', cardId: '999001', condition: 'NM', language: 'EN', foilState: 'standard', status: 'active', pricePkn: null, game: 'pokemon' },
    { id: 'r3', cardId: '801148', condition: 'NM', language: 'EN', foilState: 'standard', status: 'active', pricePkn: null, game: 'riftbound' },
    { id: 'r4', cardId: '801149', condition: 'NM', language: 'EN', foilState: 'standard', status: 'active', pricePkn: null, game: 'riftbound' },
  ];
  const byId = Object.fromEntries(rows.map((r) => [r.id, r]));
  const saved = new Map();
  const slicesAsked = [];
  const marketGames = [];

  await startPriceRun(rows, {
    books: makeBooks(),
    liveRow: (id) => byId[id],
    gameOf: (row) => row.game,
    compKeyOf: (row) => `${row.cardId}:${row.condition}:${row.language}:`,
    loadMarket: async (_groupRows, g) => {
      marketGames.push(g);
      if (g === 'pokemon') {
        return {
          ok: true,
          prices: {
            '255316:NM:EN:': { ctMatchedPkn: 4278, soldMedianPkn: 2892 },
            '999001:NM:EN:': { ctMatchedPkn: null, sources: { cardmarket: { trend: { F: { pkn: 310 } } } } },
          },
        };
      }
      return {
        ok: true,
        prices: {
          '801148:NM:EN:': { ctMatchedPkn: null, sources: { cardmarket: { trend: { F: { pkn: 520 } } } } },
          '801149:NM:EN:': { ctMatchedPkn: null, pokoinCheapestPkn: null },
        },
      };
    },
    loadSlices: async (cardId) => {
      slicesAsked.push(cardId);
      if (cardId === '999001') {
        return {
          ok: true,
          slices: [{ day: '2026-12-15', condition: 'NM', language: 'EN', reverse: false, firstEdition: false, graded: false, medianPkn: 450 }],
        };
      }
      return { ok: true, slices: [] };
    },
    loadCheapest: async () => {
      throw new Error('loadCheapest must not run when loadMarket already answered');
    },
    save: async (row, patch) => {
      saved.set(row.id, patch.pricePkn);
      byId[row.id] = { ...byId[row.id], ...patch };
      return true;
    },
    retry: () => {},
  });

  assert.deepEqual(marketGames.sort(), ['pokemon', 'riftbound']);
  // r1 (Delibird) was priced directly from active daily dump — never queried sold slices!
  assert.ok(!slicesAsked.includes('255316'), 'active daily-dump row skips sold slices call');
  assert.equal(saved.get('r1'), 4278, 'active latest-day CardTrader offer wins over old sold comp');
  assert.equal(saved.get('r2'), 450, 'no active offer: falls back to Pokoin facet trend slice');
  assert.equal(saved.get('r3'), 520, 'no active offer and no slices: falls back to Cardmarket guide trend');
  assert.equal(saved.get('r4'), scanFallbackPricePkn(), 'no active offer and no trend: €10,000 fallback');
});

test('startPriceRun uses a listed cheapest before the €10,000 fallback', async () => {
  const row = {
    id: 'mtg1',
    cardId: '837528',
    condition: 'NM',
    language: 'EN',
    foilState: 'standard',
    status: 'active',
    pricePkn: null,
    game: 'magic',
  };
  const byId = { mtg1: row };
  const saved = new Map();
  await startPriceRun([row], {
    books: makeBooks(),
    liveRow: (id) => byId[id],
    gameOf: (entry) => entry.game,
    compKeyOf: (entry) => `${entry.cardId}:${entry.condition}:${entry.language}:`,
    loadMarket: async () => ({
      ok: true,
      prices: {
        '837528:NM:EN:': { ctMatchedPkn: null, ctCheapestPkn: 64, pokoinCheapestPkn: null },
      },
    }),
    loadSlices: async () => ({ ok: true, slices: [] }),
    loadCheapest: async () => {
      throw new Error('loadCheapest must not run when loadMarket already answered');
    },
    save: async (entry, patch) => {
      saved.set(entry.id, patch.pricePkn);
      return true;
    },
    retry: () => {},
  });
  assert.equal(saved.get('mtg1'), 64, 'blueprint cheapest 0.32 EUR / 64 PKN beats the €10,000 fallback');
  assert.notEqual(saved.get('mtg1'), scanFallbackPricePkn());
});

test('startPriceRun retries instead of falling back to €10,000 when loadMarket fails transiently', async () => {
  const row = { id: 'r1', cardId: '255316', condition: 'NM', language: 'EN', foilState: 'standard', status: 'active', pricePkn: null, game: 'pokemon' };
  let retried = 0;
  let saved = false;
  await startPriceRun([row], {
    books: makeBooks(),
    liveRow: () => row,
    gameOf: () => 'pokemon',
    loadMarket: async () => ({ ok: false, prices: null }),
    loadSlices: async () => ({ ok: true, slices: [] }),
    save: async () => {
      saved = true;
      return true;
    },
    retry: () => { retried += 1; },
  });
  assert.equal(saved, false);
  assert.equal(retried, 1);
});
