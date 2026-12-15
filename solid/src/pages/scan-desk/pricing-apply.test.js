import assert from 'node:assert/strict';
import test from 'node:test';

import {
  batchPricingWasAsked,
  noPriceReason,
  pricingApplyBodies,
  pricingRowReasons,
  pricingSummaryLine,
} from './pricing.js';

const STRATEGY = 'st_cardmarket_undercut';
const GROUP = 'g_cheap_staples';

/** What the desk holds when submit runs: a price and whether it was suggested. */
const deskRows = [
  { id: 'i1', pricePkn: 420, priceSuggested: true },
  { id: 'i2', pricePkn: 900, priceSuggested: false },
  { id: 'i3', pricePkn: null, priceSuggested: false },
];

const pricingData = {
  strategies: [{ id: STRATEGY, name: 'Undercut 5% · Cardmarket', source: 'cardmarket' }],
  groups: [{ id: GROUP, name: 'Cheap staples', strategyId: STRATEGY }],
};

test('a row that got the desk suggestion is priced by the strategy it named', () => {
  const result = { rowPricing: [{ listingId: 'l1', itemId: 'i1', priced: true, strategyId: STRATEGY }] };
  assert.deepEqual(pricingApplyBodies(result, [deskRows[0]]), [{ strategyId: STRATEGY, listingIds: ['l1'] }]);
});

test('a row whose price the seller typed is never priced over', () => {
  const result = { rowPricing: [{ listingId: 'l2', itemId: 'i2', priced: true, strategyId: STRATEGY }] };
  assert.deepEqual(pricingApplyBodies(result, [deskRows[1]]), []);
});

test('a row that left with no price is sent even when the answer says it was priced', () => {
  const result = {
    rowPricing: [
      { listingId: 'l3', itemId: 'i3', priced: true, strategyId: STRATEGY },
      { listingId: 'l4', itemId: 'i4', strategyId: STRATEGY },
    ],
  };
  const rows = [{ id: 'i3' }, { id: 'i4', pricePkn: 0, priceSuggested: false }];
  assert.deepEqual(pricingApplyBodies(result, rows), [{ strategyId: STRATEGY, listingIds: ['l3', 'l4'] }]);
});

test('a pricing group follows the same rule as a strategy', () => {
  const result = {
    rowPricing: [
      { listingId: 'l1', itemId: 'i1', priced: true, groupId: GROUP },
      { listingId: 'l2', itemId: 'i2', priced: true, groupId: GROUP },
      { listingId: 'l3', itemId: 'i3', priced: false, groupId: GROUP },
    ],
  };
  assert.deepEqual(pricingApplyBodies(result, deskRows), [{ groupId: GROUP, listingIds: ['l1', 'l3'] }]);
});

test('one call per choice, groups first, rows that chose none left out', () => {
  const result = {
    rowPricing: [
      { listingId: 'l1', itemId: 'i1', priced: true, strategyId: STRATEGY },
      { listingId: 'l2', itemId: 'i2', priced: true, groupId: GROUP },
      { listingId: 'l3', itemId: 'i3', priced: true, groupId: GROUP },
      { listingId: 'l4', itemId: 'i4', priced: false, none: true },
    ],
  };
  const rows = [
    { id: 'i1', pricePkn: 420, priceSuggested: true },
    { id: 'i2', pricePkn: 300, priceSuggested: true },
    { id: 'i3', pricePkn: null, priceSuggested: false },
    { id: 'i4', pricePkn: null, priceSuggested: false },
  ];
  assert.deepEqual(pricingApplyBodies(result, rows), [
    { groupId: GROUP, listingIds: ['l2', 'l3'] },
    { strategyId: STRATEGY, listingIds: ['l1'] },
  ]);
});

test('a row that asked for no pricing leaves the desk with nothing to apply', () => {
  const result = { rowPricing: [{ listingId: 'l4', itemId: 'i4', priced: false, none: true }] };
  assert.deepEqual(pricingApplyBodies(result, [{ id: 'i4' }]), []);
  assert.equal(batchPricingWasAsked(result), false);
});

test('an answer that does not list the rows prices the batch choice over all of them', () => {
  const result = { pricing: { strategyId: STRATEGY }, created: [{ listingId: 'l1' }, { listingId: 'l2' }] };
  assert.deepEqual(pricingApplyBodies(result, deskRows), [{ strategyId: STRATEGY, listingIds: ['l1', 'l2'] }]);
  assert.equal(batchPricingWasAsked(result), true);
});

test('the line after the calls counts the priced, the kept and the unpriced', () => {
  const result = {
    rowPricing: [
      { listingId: 'l1', itemId: 'i1', priced: true, strategyId: STRATEGY },
      { listingId: 'l2', itemId: 'i2', priced: true, strategyId: STRATEGY },
      { listingId: 'l3', itemId: 'i3', priced: false, strategyId: STRATEGY },
    ],
  };
  const answers = [{ applied: 1, activated: 0, noComp: 1, failed: [] }];
  assert.equal(
    pricingSummaryLine(result, deskRows, answers, pricingData),
    'Priced 1 card with Undercut 5% · Cardmarket; 1 kept your typed price; 1 has no Cardmarket price yet',
  );
});

test('the line names the group and counts every call together', () => {
  const result = {
    rowPricing: [
      { listingId: 'l1', itemId: 'i1', priced: true, groupId: GROUP },
      { listingId: 'l2', itemId: 'i2', priced: true, groupId: GROUP },
      { listingId: 'l3', itemId: 'i3', priced: false, groupId: GROUP },
    ],
  };
  const answers = [{ applied: 2, activated: 1, noComp: 1, failed: [] }];
  assert.equal(
    pricingSummaryLine(result, deskRows, answers, pricingData),
    'Priced 2 cards with Cheap staples; 1 kept your typed price; 1 has no Cardmarket price yet',
  );
});

test('the line still speaks when the strategies are not loaded', () => {
  const result = { rowPricing: [{ listingId: 'l1', itemId: 'i1', priced: true, strategyId: STRATEGY }] };
  assert.equal(
    pricingSummaryLine(result, [deskRows[0]], [], {}),
    'Priced 0 cards with Strategy not found; 0 kept your typed price; 0 have no market price yet',
  );
});

test('an unpriced row is told about in the row, from the reason or the source status', () => {
  const said = (extra) => ({ source: 'cardmarket', finalPkn: null, ...extra });
  assert.equal(noPriceReason(said({ reason: 'Cardmarket has no price for this card' })), 'Cardmarket has no price for this card');
  assert.equal(noPriceReason(said({ sourceStatus: 'unavailable' })), 'Cardmarket data is not available right now');
  assert.equal(noPriceReason(said({ sourceStatus: 'unconfigured' })), 'Cardmarket is not set up');
  assert.equal(noPriceReason(said({ sourceStatus: 'empty' })), 'Cardmarket has no price for this card');
  assert.equal(noPriceReason({ source: 'cardmarketoffers', finalPkn: null, sourceStatus: 'unavailable' }), 'Cardmarket data is not available right now');
  assert.equal(noPriceReason(said({ finalPkn: 95, reason: 'Cardmarket has no price for this card' })), '', 'a priced row says nothing');
  assert.equal(noPriceReason(said({})), '', 'no status: nothing to claim');
  assert.equal(noPriceReason(null), '');
});

test('only the rows that were asked about and not priced get a note', () => {
  const result = {
    rowPricing: [
      { listingId: 'l1', itemId: 'i1', priced: false, strategyId: STRATEGY },
      { listingId: 'l2', itemId: 'i2', priced: false, strategyId: STRATEGY },
      { listingId: 'l3', itemId: 'i3', priced: true, strategyId: STRATEGY },
      { listingId: 'l4', itemId: 'i4', priced: false, none: true },
    ],
  };
  const answers = [{
    explain: {
      l1: { source: 'cardmarket', finalPkn: null, reason: 'Cardmarket has no price for this card' },
      l2: { source: 'cardmarket', finalPkn: null, sourceStatus: 'unavailable' },
      l3: { source: 'cardmarket', finalPkn: 95 },
    },
  }];
  assert.deepEqual(pricingRowReasons(result, deskRows, answers), {
    i1: 'Cardmarket has no price for this card',
    i2: 'Cardmarket data is not available right now',
  });
});
