import test from 'node:test';
import assert from 'node:assert/strict';
import {
  allocateDeckOffers,
  buildDeckSellRows,
  comparePrice,
  comparePriceHint,
  computeSellPricePkn,
  deckRowRefPkn,
  filterExpansionPrintings,
  formatDecklistText,
  livePriceFields,
  nextDeckSellSort,
  normalizeDeckSections,
  sortDeckSellRows,
  summarizeDeck,
} from './decklist-commerce.js';

const SAMPLE_PAYLOAD = {
  decklist: { id: '30015', deckName: 'Dragapult', priceUsd: 45.93, priceEur: 32.35 },
  sections: [
    {
      key: 'pokemon',
      label: 'Pokémon',
      cards: [
        { section: 'pokemon', count: 4, name: 'Drakloak', set: 'TWM', num: '129', marketplaceCardId: 575662, usdPrice: 0.21, eurPrice: 0.12 },
        { section: 'pokemon', count: 1, name: 'Dudunsparce ex', set: 'JTG', num: '121', marketplaceCardId: null, usdPrice: 0.5, eurPrice: 0.3 },
      ],
    },
    {
      key: 'trainer',
      label: 'Trainer',
      cards: [
        { section: 'trainer', count: 2, name: 'Buddy-Buddy Poffin', set: 'TEF', num: '144', marketplaceCardId: 562294, usdPrice: 0.25, eurPrice: 0.15 },
      ],
    },
  ],
};

test('normalizeDeckSections computes section counts and stable keys', () => {
  const sections = normalizeDeckSections(SAMPLE_PAYLOAD);
  assert.equal(sections.length, 2);
  assert.equal(sections[0].count, 5);
  assert.equal(sections[1].count, 2);
  assert.equal(sections[0].cards[0].marketplaceCardId, '575662');
  assert.equal(sections[0].cards[1].marketplaceCardId, '');
  assert.notEqual(sections[0].cards[0]._key, sections[0].cards[1]._key);
});

test('allocateDeckOffers skips reserve/cardtrader_live and spans multiple listings for qty', () => {
  const listings = [
    { id: 'ct-1', pricePkn: 10, quantityAvailable: 10, condition: 'NM', language: 'EN', source: 'cardtrader_live', reserveAvailable: true },
    { id: 'jp-nm', pricePkn: 15, quantityAvailable: 4, condition: 'NM', language: 'JP', source: 'pokoin_user_listing' },
    { id: 'en-sp', pricePkn: 18, quantityAvailable: 3, condition: 'SP', language: 'EN', source: 'pokoin_user_listing' },
    { id: 'en-nm-1', pricePkn: 25, quantityAvailable: 2, condition: 'NM', language: 'EN', source: 'pokoin_user_listing' },
    { id: 'en-nm-2', pricePkn: 30, quantityAvailable: 1, condition: 'NM', language: 'EN', source: 'pokoin_user_listing' },
  ];
  const plan = allocateDeckOffers(4, listings);
  assert.equal(plan.filledQty, 4);
  assert.equal(plan.missingQty, 0);
  // Picks EN NM (2 @ 25), EN NM (1 @ 30), then EN SP (1 @ 18) = 98 PKN.
  assert.deepEqual(
    plan.allocations.map((a) => [a.offer.id, a.qty]),
    [['en-nm-1', 2], ['en-nm-2', 1], ['en-sp', 1]],
  );
  assert.equal(plan.subtotalPkn, 98);
});

test('summarizeDeck combines live Pokoin prices with reference fallbacks', () => {
  const sections = normalizeDeckSections(SAMPLE_PAYLOAD);
  const cheapestMap = { '575662': 22 };
  const directPlanMap = {
    '562294': { filledQty: 2, missingQty: 0, subtotalPkn: 52, allocations: [] },
  };
  const summary = summarizeDeck(sections, cheapestMap, directPlanMap, SAMPLE_PAYLOAD.decklist);
  assert.equal(summary.totalCopies, 7);
  assert.equal(summary.uniqueCards, 3);
  assert.equal(summary.linkedCards, 2);
  assert.equal(summary.unlinkedCards, 1);
  // 4*22 (live) + 1*60 (0.30 EUR / 0.005) + 2*26 (cart) = 88 + 60 + 52 = 200
  assert.equal(summary.fullDeckPkn, 200);
  assert.equal(summary.cartReadyCopies, 2);
  assert.equal(summary.cartSubtotalPkn, 52);
  assert.equal(summary.priceUsd, 45.93);
  assert.equal(summary.priceEur, 32.35);
});

test('formatDecklistText produces clean PTCGL/Limitless output', () => {
  const sections = normalizeDeckSections(SAMPLE_PAYLOAD);
  const txt = formatDecklistText(sections);
  assert.match(txt, /Pokémon: 5\n4 Drakloak TWM 129\n1 Dudunsparce ex JTG 121/);
  assert.match(txt, /Trainer: 2\n2 Buddy-Buddy Poffin TEF 144/);
});

test('buildDeckSellRows and computeSellPricePkn pre-price matched cards and flag unmatched', () => {
  const sections = normalizeDeckSections(SAMPLE_PAYLOAD);
  const rows = buildDeckSellRows(sections, { '575662': 100 }, { condition: 'NM', language: 'EN', priceMode: 'undercut5' });
  assert.equal(rows.length, 3);
  assert.equal(rows[0].matched, true);
  assert.equal(rows[0].included, true);
  assert.equal(rows[0].pricePkn, 95);
  assert.equal(rows[1].matched, false);
  assert.equal(rows[1].included, false);
  assert.equal(deckRowRefPkn({ eurPrice: 0.3 }), 60);
  assert.equal(computeSellPricePkn({ liveLowPkn: 100, refPkn: 80 }, 'market'), 80);
  assert.equal(computeSellPricePkn({ liveLowPkn: 100, refPkn: 80 }, 'plus10'), 110);
});

test('nextDeckSellSort cycles default -> opposite -> reset', () => {
  const s1 = nextDeckSellSort({ key: '', dir: 'asc' }, 'unit');
  assert.deepEqual(s1, { key: 'unit', dir: 'desc' });
  const s2 = nextDeckSellSort(s1, 'unit');
  assert.deepEqual(s2, { key: 'unit', dir: 'asc' });
  const s3 = nextDeckSellSort(s2, 'unit');
  assert.deepEqual(s3, { key: '', dir: 'asc' });

  const c1 = nextDeckSellSort({ key: '', dir: 'asc' }, 'card');
  assert.deepEqual(c1, { key: 'card', dir: 'asc' });
  const c2 = nextDeckSellSort(c1, 'card');
  assert.deepEqual(c2, { key: 'card', dir: 'desc' });
});

test('sortDeckSellRows orders by card, qty, condition, language, finish, unit, and total', () => {
  const rows = [
    { key: 'a', name: 'Drakloak', qty: 4, condition: 'MP', language: 'IT', foilState: 'reverse', pricePkn: 20 },
    { key: 'b', name: 'Budew', qty: 2, condition: 'NM', language: 'EN', foilState: 'holo', pricePkn: 100 },
    { key: 'c', name: 'Dragapult ex', qty: 3, condition: 'SP', language: 'DE', foilState: 'standard', pricePkn: 250 },
  ];
  assert.deepEqual(sortDeckSellRows(rows, '', 'asc').map((r) => r.key), ['a', 'b', 'c']);
  assert.deepEqual(sortDeckSellRows(rows, 'card', 'asc').map((r) => r.key), ['b', 'c', 'a']);
  assert.deepEqual(sortDeckSellRows(rows, 'card', 'desc').map((r) => r.key), ['a', 'c', 'b']);
  assert.deepEqual(sortDeckSellRows(rows, 'qty', 'desc').map((r) => r.key), ['a', 'c', 'b']);
  assert.deepEqual(sortDeckSellRows(rows, 'condition', 'asc').map((r) => r.key), ['b', 'c', 'a']);
  assert.deepEqual(sortDeckSellRows(rows, 'language', 'asc').map((r) => r.key), ['c', 'b', 'a']);
  assert.deepEqual(sortDeckSellRows(rows, 'finish', 'asc').map((r) => r.key), ['c', 'a', 'b']);
  assert.deepEqual(sortDeckSellRows(rows, 'unit', 'desc').map((r) => r.key), ['c', 'b', 'a']);
  assert.deepEqual(sortDeckSellRows(rows, 'total', 'desc').map((r) => r.key), ['c', 'b', 'a']);
  assert.deepEqual(sortDeckSellRows(rows, 'total', 'asc').map((r) => r.key), ['a', 'b', 'c']);
});

test('filterExpansionPrintings matches set name, accents, resolved set code, number, and multi-token queries', () => {
  const printings = [
    { id: '1', set: 'Twilight Masquerade', number: '129/167', rarity: 'Uncommon' },
    { id: '2', set: 'Prismatic Evolutions - Poké Ball', number: '072/131', rarity: 'Poké Ball Reverse Holo' },
    { id: '3', set: 'Prismatic Evolutions - Master Ball', number: '072/131', rarity: 'Master Ball Reverse Holo' },
    { id: '4', set: 'Shining Fates', number: 'SV61', rarity: 'Shiny Rare' },
  ];
  const codeOf = (c) => ({ 'Twilight Masquerade': 'TWM', 'Shining Fates': 'SHF' }[c.set] || 'PRE');
  assert.equal(filterExpansionPrintings(printings, '', codeOf).length, 4);
  assert.deepEqual(filterExpansionPrintings(printings, 'twm', codeOf).map((c) => c.id), ['1']);
  assert.deepEqual(filterExpansionPrintings(printings, 'pre master', codeOf).map((c) => c.id), ['3']);
  assert.deepEqual(filterExpansionPrintings(printings, 'poke ball', codeOf).map((c) => c.id), ['2']);
  assert.deepEqual(filterExpansionPrintings(printings, 'sv61', codeOf).map((c) => c.id), ['4']);
  assert.deepEqual(filterExpansionPrintings(printings, 'nonexistent', codeOf), []);
});

test('filterExpansionPrintings expands TCG collector aliases like fa, full art, sir, ir, ur, mb, pb', () => {
  const printings = [
    { id: 'reg', set: 'Mega Evolution', number: '119/132', rarity: 'Card' },
    { id: 'ur', set: 'Mega Evolution', number: 'Ultra Rare | 169/132', rarity: 'Card' },
    { id: 'sir', set: 'Mega Evolution', number: 'Special Illustration Rare | 184/132', rarity: 'Card' },
    { id: 'mb', set: 'Prismatic Evolutions - Master Ball', number: 'Master Ball Reverse Holo | 072/131', rarity: 'Card' },
    { id: 'pb', set: 'Prismatic Evolutions - Poké Ball', number: 'Poké Ball Reverse Holo | 072/131', rarity: 'Card' },
    { id: 'ir', set: 'Shrouded Fable', number: 'Illustration Rare | 072/064', rarity: 'Card' },
    { id: 'sfa-reg', set: 'Shrouded Fable', number: '045/064', rarity: 'Common' },
  ];
  const codeOf = (c) => ({ 'Mega Evolution': 'MEG', 'Shrouded Fable': 'SFA' }[c.set] || 'PRE');
  assert.deepEqual(filterExpansionPrintings(printings, 'fa', codeOf).map((c) => c.id), ['ur', 'sir', 'ir']);
  assert.deepEqual(filterExpansionPrintings(printings, 'full art', codeOf).map((c) => c.id), ['ur', 'sir', 'ir']);
  assert.deepEqual(filterExpansionPrintings(printings, 'meg fa', codeOf).map((c) => c.id), ['ur', 'sir']);
  assert.deepEqual(filterExpansionPrintings(printings, 'sir', codeOf).map((c) => c.id), ['sir']);
  assert.deepEqual(filterExpansionPrintings(printings, 'ur', codeOf).map((c) => c.id), ['ur']);
  assert.deepEqual(filterExpansionPrintings(printings, 'mb', codeOf).map((c) => c.id), ['mb']);
  assert.deepEqual(filterExpansionPrintings(printings, 'pb', codeOf).map((c) => c.id), ['pb']);
  assert.deepEqual(filterExpansionPrintings(printings, 'fable', codeOf).map((c) => c.id), ['ir', 'sfa-reg']);
});

test('comparePrice: the live price with its source, else the reference', () => {
  const native = { refPkn: 9, pricePkn: 30, ...livePriceFields({ pkn: 24.4, provider: 'pokoin_native', listingCount: 1, updatedAt: 'x' }) };
  assert.deepEqual(comparePrice(native), { source: 'pokoin', pkn: 24 });
  assert.deepEqual(comparePriceHint(native, { time: () => '10:18' }), ['Lowest on Pokoin', '1 listing · 10:18', 'You are above it', 'Click to use it']);
  const market = { pricePkn: 22, ...livePriceFields({ pkn: 22, provider: 'cardtrader', listingCount: 339 }) };
  assert.deepEqual(comparePriceHint(market), ['Lowest on CardTrader', '339 listings', 'You are at or below it']);
  assert.deepEqual(comparePrice({ refPkn: 9, ...livePriceFields(undefined) }), { source: 'reference', pkn: 9 });
  assert.deepEqual(comparePriceHint({}), []);
});
