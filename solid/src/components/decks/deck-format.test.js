import assert from 'node:assert/strict';
import test from 'node:test';
import { splitOwnedDesk } from '../../../../market/src/collection-holdings.js';
import {
  addCardToItems,
  competitiveSectionsToDeckItems,
  countDeckCards,
  deckFanImages,
  formatDeckMoney,
  formatDeckShortMoney,
  moveGridIndex,
  moveItemSection,
  ownedCountsFromCollection,
  primarySectionProgress,
  removeCardFromItems,
  ruleStateOf,
  splitMoneyParts,
  virtualWindow,
} from './deck-format.js';

test('formatDeckMoney never shows bare PKN alone for non-PKN buyers', () => {
  const fmtFiat = (pkn, cur) => `${(pkn * 0.005).toFixed(2)} ${cur}`;
  const fmtPkn = (pkn) => `${pkn} PKN`;

  // Even if buyerFormat returns bare PKN, a EUR buyer gets local currency too.
  const eur = formatDeckMoney(2000, {
    currency: 'EUR',
    buyerFormatFn: () => '2000 PKN',
    formatFiatFn: fmtFiat,
    formatPknFn: fmtPkn,
  });
  assert.equal(eur, '10.00 EUR (2000 PKN)');
  assert.deepEqual(splitMoneyParts(eur), { main: '10.00 EUR', sub: '2000 PKN' });

  const shortEur = formatDeckShortMoney(2000, { currency: 'EUR', formatFiatFn: fmtFiat, formatPknFn: fmtPkn });
  assert.equal(shortEur, '10.00 EUR');

  const pknOnly = formatDeckMoney(2000, { currency: 'PKN', formatFiatFn: fmtFiat, formatPknFn: fmtPkn });
  assert.equal(pknOnly, '2000 PKN');
});

test('item mutations add, remove, move sections, and exclude bench from playable count', () => {
  const card = { key: 'OP01-016', cardId: '452110', name: 'Nami', number: 'OP01-016', set: 'Romance Dawn' };
  let items = addCardToItems([], card, 'main', 2);
  items = addCardToItems(items, card, 'bench', 1);
  assert.equal(countDeckCards({ items }), 2);

  items = moveItemSection(items, 'OP01-016', 'bench', 'main');
  assert.equal(items.length, 1);
  assert.equal(items[0].qty, 3);

  items = removeCardFromItems(items, 'OP01-016', 'main', 1);
  assert.equal(items[0].qty, 2);
});

test('virtualWindow returns only visible rows plus overscan for 30,000 cards', () => {
  const win = virtualWindow({
    totalItems: 30000,
    columns: 5,
    rowHeight: 240,
    scrollTop: 24000,
    viewportHeight: 960,
    overscanRows: 1,
  });
  assert.equal(win.totalRows, 6000);
  assert.equal(win.startRow, 99);
  assert.equal(win.endRow, 105);
  assert.equal(win.endIndex - win.startIndex, 30);
});

test('moveGridIndex navigates rows and clamps bounds', () => {
  assert.equal(moveGridIndex(0, 'ArrowRight', 4, 10), 1);
  assert.equal(moveGridIndex(0, 'ArrowDown', 4, 10), 4);
  assert.equal(moveGridIndex(2, 'ArrowUp', 4, 10), 2);
  assert.equal(moveGridIndex(9, 'ArrowRight', 4, 10), 9);
  assert.equal(moveGridIndex(7, 'ArrowDown', 4, 10), 9);
});

test('competitiveSectionsToDeckItems merges pokemon/trainer/energy into main', () => {
  const items = competitiveSectionsToDeckItems([
    { key: 'pokemon', cards: [{ marketplaceCardId: '101', name: 'Charizard ex', set: 'OBF', num: '125', count: 2 }] },
    { key: 'trainer', cards: [{ marketplaceCardId: '202', name: 'Rare Candy', set: 'SVI', num: '191', count: 4 }] },
  ], 'pokemon');
  assert.equal(items.length, 2);
  assert.equal(items[0].section, 'main');
  assert.equal(items[1].section, 'main');
  assert.equal(primarySectionProgress({ items }, { sections: [{ key: 'main', min: 60, max: 60 }] }).label, '6/60');
  assert.equal(ruleStateOf([{ level: 'note' }]), 'note');
  assert.equal(ruleStateOf([{ level: 'error' }, { level: 'note' }]), 'error');
  assert.equal(ruleStateOf([]), 'ok');
});

test('deckFanImages prefers leader/hero/legend then highest-qty non-resource cards', () => {
  const deck = {
    items: [
      { key: 'E1', cardId: 'e1', section: 'main', qty: 12, image: 'https://cdn.pokoin.com/e1.png' },
      { key: 'C2', cardId: 'c2', section: 'main', qty: 2, image: 'https://cdn.pokoin.com/c2.png' },
      { key: 'C4', cardId: 'c4', section: 'main', qty: 4, image: 'https://cdn.pokoin.com/c4.png' },
      { key: 'C3', cardId: 'c3', section: 'main', qty: 3, image: 'https://cdn.pokoin.com/c3.png' },
      { key: 'L1', cardId: 'l1', section: 'leader', qty: 1, image: 'https://cdn.pokoin.com/l1.png' },
    ],
  };
  const byKey = new Map([
    ['E1', { key: 'E1', kind: 'energy', image: 'https://cdn.pokoin.com/e1.png' }],
    ['C2', { key: 'C2', kind: 'character', image: 'https://cdn.pokoin.com/c2.png' }],
    ['C4', { key: 'C4', kind: 'character', image: 'https://cdn.pokoin.com/c4.png' }],
    ['C3', { key: 'C3', kind: 'character', image: 'https://cdn.pokoin.com/c3.png' }],
    ['L1', { key: 'L1', kind: 'leader', image: 'https://cdn.pokoin.com/l1.png' }],
  ]);
  assert.deepEqual(deckFanImages(deck, { byKey }), [
    'https://cdn.pokoin.com/l1.png',
    'https://cdn.pokoin.com/c4.png',
    'https://cdn.pokoin.com/c3.png',
  ]);
});

test('ownedCountsFromCollection sums real quantities without double-counting linked listings', () => {
  const holdings = [
    { id: 'h1', cardId: '101', quantity: 3 },
    { id: 'h2', cardId: '101', quantity: 1, listingId: 'ls1' },
    { id: 'h3', cardId: '202', quantity: 2 },
  ];
  const listings = [
    { id: 'ls1', cardId: '101', quantityAvailable: 1, status: 'active' },
    { id: 'ls2', cardId: '303', quantityAvailable: 4, status: 'active' },
  ];
  const counts = ownedCountsFromCollection(holdings, listings, splitOwnedDesk);
  assert.equal(counts.get('101'), 4);
  assert.equal(counts.get('202'), 2);
  assert.equal(counts.get('303'), 4);
});
