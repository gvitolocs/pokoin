import assert from 'node:assert/strict';
import test from 'node:test';
import { quoteLabel } from './pkn.js';
import { isOversizedCard, isSingleKind, printingIdentity, suggestKind } from './identity.js';
import { normalizeSearchTab, printingMatchesSearchTab } from './search-kind.js';
import { groupArtworkRows, isSetDeskCard } from './search-filters.js';
import {
  getPriceUnit,
  prefersPkn,
  setPriceUnit,
  subscribePriceUnit,
} from './price-unit.js';

// PH-C051 stock-quote tile: the pieces that decide which tiles go text-free,
// how a price splits into amount + unit, and the viewer price-unit preference.

test('quoteLabel splits a PKN price into amount + unit in local fiat', () => {
  // 1 PKN = €0.005, so 2642 Pkn -> €13.21 (checkout cent rounding).
  assert.deepEqual(quoteLabel(2642, { currency: 'EUR' }), { amount: '13.21', code: 'EUR', isPkn: false });
  // DKK uses the EUR->DKK peg, same minor-unit rounding.
  const dkk = quoteLabel(2642, { currency: 'DKK' });
  assert.equal(dkk.code, 'DKK');
  assert.equal(dkk.isPkn, false);
});

test('quoteLabel with preferPkn shows PKN in both halves', () => {
  assert.deepEqual(quoteLabel(2642, { preferPkn: true }), { amount: '2642', code: 'PKN', isPkn: true });
  assert.equal(quoteLabel(2642, { preferPkn: true, currency: 'EUR' }).code, 'PKN');
});

test('quoteLabel is null for a missing or non-positive price', () => {
  assert.equal(quoteLabel(null), null);
  assert.equal(quoteLabel(0), null);
  assert.equal(quoteLabel(-5), null);
  assert.equal(quoteLabel('x'), null);
});

test('isSingleKind is the ONE text-free decision: singles yes, sealed/album no', () => {
  assert.equal(isSingleKind({ name: 'Charizard ex', number: '100/076', itemKind: 'single', productType: 'card' }), true);
  // A genuine printed n/m without the stamp still classifies as a single.
  assert.equal(isSingleKind({ name: 'Pikachu', card_number: '025/083' }), true);
  // Oversized cards are singles (with Oversized label); sealed products, boxes, and bundles keep product tiles.
  assert.equal(isSingleKind({ name: 'Booster Box', productType: 'product' }), false);
  assert.equal(isSingleKind({ name: 'Jumbo Oversized Pikachu', productType: 'jumbo', itemKind: 'single' }), true);
  assert.equal(isSingleKind({ name: 'Eevee Theme Deck' }), false);
  assert.equal(isSingleKind({}), false);
  assert.equal(isSingleKind(null), false);
});

test('price unit defaults to local and only accepts local or pkn', () => {
  setPriceUnit('local');
  assert.equal(getPriceUnit(), 'local');
  assert.equal(prefersPkn(), false);
  assert.equal(setPriceUnit('pkn'), 'pkn');
  assert.equal(prefersPkn(), true);
  assert.equal(setPriceUnit('gold'), 'local');
  setPriceUnit('local');
});

test('price unit notifies subscribers only on a real change', () => {
  setPriceUnit('local');
  let hits = 0;
  const off = subscribePriceUnit(() => { hits += 1; });
  setPriceUnit('pkn');
  setPriceUnit('pkn');
  assert.equal(hits, 1);
  setPriceUnit('local');
  assert.equal(hits, 2);
  off();
  setPriceUnit('pkn');
  assert.equal(hits, 2);
  setPriceUnit('local');
});

test('oversized cards classify as Singles with Oversized label, excluded from Products and Artist piles', () => {
  const oversized = {
    id: '451410',
    name: 'Dark Sylveon V',
    set_name: 'SWSH Black Star Promos',
    card_number: 'Jumbo Oversized | SWSH134',
    item_kind: 'single',
    product_type: 'jumbo',
    version: 'v342484',
  };
  const normal = {
    id: '342484',
    name: 'Dark Sylveon V',
    set_name: 'SWSH Black Star Promos',
    card_number: 'Holo Promo | SWSH134',
    item_kind: 'single',
    product_type: 'card',
    version: 'v342484',
  };
  const jumboIceCream = {
    id: '713754',
    name: 'Jumbo Ice Cream',
    set_name: 'Phantasmal Flames',
    card_number: '091/094',
    item_kind: 'single',
    product_type: 'card',
  };
  assert.equal(suggestKind(oversized), 'Oversized');
  assert.equal(isOversizedCard(oversized), true);
  assert.equal(isSingleKind(oversized), true);
  assert.equal(isSetDeskCard(oversized), false);
  assert.equal(isSetDeskCard(normal), true);
  assert.equal(printingMatchesSearchTab(oversized, 'singles'), true);
  assert.equal(printingMatchesSearchTab(oversized, 'product'), false);
  assert.equal(normalizeSearchTab('jumbo'), 'singles');
  assert.equal(normalizeSearchTab('oversized'), 'singles');
  assert.equal(printingIdentity(oversized).rarity, 'Oversized');
  assert.equal(printingIdentity(oversized).number, 'SWSH134');

  // Jumbo Ice Cream is a normal Trainer card, not Oversized.
  assert.equal(suggestKind(jumboIceCream), 'Singles');
  assert.equal(isOversizedCard(jumboIceCream), false);
  assert.equal(isSetDeskCard(jumboIceCream), true);

  // Oversized cards do not appear on artist artwork piles.
  const groups = groupArtworkRows([normal, oversized]);
  assert.equal(groups.length, 1);
  assert.equal(groups[0].cards.length, 1);
  assert.equal(groups[0].cards[0].id, '342484');
});
