import assert from 'node:assert/strict';
import test from 'node:test';

import { initialHoldingAsks, persistedHoldingPricePkn, splitOwnedDesk } from './collection-holdings.js';

test('splitOwnedDesk keeps unlinked physical collection copies held even when the same cardId is listed', () => {
  const holdings = [
    { id: 'scan:1', cardId: '548430', condition: 'MP', language: 'IT', quantity: 1 },
    { id: 'scan:2', cardId: '548431', condition: 'NM', language: 'EN', quantity: 1, listingId: 'lst-2' },
    { id: 'scan:3', cardId: '548432', condition: 'SP', language: 'EN', quantity: 1 },
  ];
  const listings = [
    // Unrelated live CardTrader listing sharing cardId 548430 with scan:1
    { id: 'ct-1', cardId: '548430', status: 'active', quantityAvailable: 2, sourceListingId: 'ct:999' },
    // Explicitly linked by holding.listingId
    { id: 'lst-2', cardId: '548431', status: 'active', quantityAvailable: 1 },
    // Explicitly linked by listing.sourceListingId === holding.id
    { id: 'lst-3', cardId: '548432', status: 'active', quantityAvailable: 1, sourceListingId: 'scan:3' },
  ];

  const { held, listed } = splitOwnedDesk(holdings, listings);
  assert.equal(held.length, 1);
  assert.equal(held[0].holding.id, 'scan:1');
  assert.equal(listed.length, 3);
  assert.deepEqual(
    listed.map((e) => [e.kind, e.listing.id, e.holding?.id || null]),
    [
      ['linked', 'lst-2', 'scan:2'],
      ['listing', 'ct-1', null],
      ['linked', 'lst-3', 'scan:3'],
    ],
  );
});

test('persistedHoldingPricePkn reads the saved trade price and never a zero or a junk value', () => {
  assert.equal(persistedHoldingPricePkn({ pricePkn: 250 }), 250);
  assert.equal(persistedHoldingPricePkn({ pricePkn: '12.5' }), 12.5);
  assert.equal(persistedHoldingPricePkn({ tradeValuePkn: 90 }), 90);
  assert.equal(persistedHoldingPricePkn({ pricePkn: 250, tradeValuePkn: 90 }), 250);
  assert.equal(persistedHoldingPricePkn({ pricePkn: null, tradeValuePkn: 90 }), 90);
  assert.equal(persistedHoldingPricePkn({ pricePkn: 0 }), null);
  assert.equal(persistedHoldingPricePkn({ pricePkn: -4 }), null);
  assert.equal(persistedHoldingPricePkn({ pricePkn: '' }), null);
  assert.equal(persistedHoldingPricePkn({ pricePkn: 'abc' }), null);
  assert.equal(persistedHoldingPricePkn({ pricePkn: Number.NaN }), null);
  assert.equal(persistedHoldingPricePkn({}), null);
  assert.equal(persistedHoldingPricePkn(), null);
});

test('initialHoldingAsks maps only the rows that carry a saved price', () => {
  const rows = [
    { id: 'scan:1', pricePkn: 250 },
    { id: 'scan:2' },
    { id: 'scan:3', pricePkn: 0 },
    { id: 'scan:4', tradeValuePkn: 12.5 },
  ];
  assert.deepEqual(initialHoldingAsks(rows), { 'scan:1': 250, 'scan:4': 12.5 });
  assert.deepEqual(initialHoldingAsks([]), {});
  assert.deepEqual(initialHoldingAsks(), {});
});
