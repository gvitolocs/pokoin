import assert from 'node:assert/strict';
import test from 'node:test';

import {
  ORIGINS,
  describeOrigins,
  duplicateKey,
  existingDuplicatesFor,
  findCrossSourceDuplicates,
  listingOrigin,
  originFacets,
  originLabel,
} from './inventory-origin.js';

const live = (row) => ({ status: 'active', quantityAvailable: 1, ...row });

test('an import source names the channel that brought the card to Pokoin', () => {
  assert.equal(listingOrigin({ source: 'cardtrader_seller_import' }), 'cardtrader');
  assert.equal(listingOrigin({ source: 'cardtrader_csv_import' }), 'cardtrader');
  assert.equal(listingOrigin({ source: 'CardTrader_Live' }), 'cardtrader');
  assert.equal(listingOrigin({ source: 'powertools_csv_import' }), 'cardmarket');
  assert.equal(listingOrigin({ source: 'cardmarket_csv_import' }), 'cardmarket');
  assert.equal(listingOrigin({ source: 'tcgplayer_csv_import' }), 'tcgplayer');
  assert.equal(listingOrigin({ source: 'stock_csv_import' }), 'csv');
});

test('a Card Rails connector key marks a connector creation', () => {
  assert.equal(listingOrigin({ source: 'pokoin_user_listing', cardrailsKey: true }), 'cardrails');
  assert.equal(listingOrigin({ source: 'pokoin_user_listing', cardrails_key: true }), 'cardrails');
  assert.equal(listingOrigin({ source: 'pokoin_user_listing', cardrailsKey: false }), 'pokoin');
  assert.equal(listingOrigin({}), 'pokoin');
});

test("Pokoin's own writers stay Pokoin even when Card Rails bound a key to them", () => {
  for (const source of ['pokoin_scan_batch', 'pokoin_user_nft', 'pokoin_collection_import']) {
    assert.equal(listingOrigin({ source, cardrailsKey: true }), 'pokoin', source);
  }
  // An import outranks the key too: Card Rails matched a CardTrader import it found on the shelf.
  assert.equal(listingOrigin({ source: 'cardtrader_seller_import', cardrailsKey: true }), 'cardtrader');
});

test('the source listing id prefix names the external market, but ct: says nothing', () => {
  assert.equal(listingOrigin({ sourceListingId: 'PT:123' }), 'cardmarket');
  assert.equal(listingOrigin({ source_listing_id: 'cm:123' }), 'cardmarket');
  assert.equal(listingOrigin({ sourceListingId: 'tp:123' }), 'tcgplayer');
  assert.equal(listingOrigin({ sourceListingId: 'ct:456705610' }), 'pokoin');
  assert.equal(listingOrigin({}), 'pokoin');
});

test('the origin the API computed wins over every local rule', () => {
  assert.equal(listingOrigin({ origin: 'cardmarket', source: 'pokoin_scan_batch', cardrailsKey: true }), 'cardmarket');
  assert.equal(listingOrigin({ origin: ' CSV ', source: 'cardtrader_seller_import' }), 'csv');
  // A value that is not an origin id is not an origin: fall back to the rules.
  assert.equal(listingOrigin({ origin: 'unknown', source: 'cardtrader_seller_import' }), 'cardtrader');
});

test('every origin id has a label, and an unknown one falls back to Pokoin', () => {
  for (const origin of ORIGINS) assert.notEqual(originLabel(origin), undefined);
  assert.equal(originLabel('cardrails'), 'Card Rails');
  assert.equal(originLabel('nope'), 'Pokoin');
});

test('duplicateKey collapses condition aliases, language and finish defaults', () => {
  assert.equal(duplicateKey({ cardId: 'c1', condition: 'PO' }), duplicateKey({ cardId: 'c1', condition: 'Poor' }));
  assert.equal(duplicateKey({ cardId: 'c1', condition: 'dmg' }), duplicateKey({ cardId: 'c1', condition: 'Poor' }));
  assert.equal(duplicateKey({ cardId: 'c1' }), duplicateKey({ cardId: 'c1', condition: 'NM' }));
  assert.equal(duplicateKey({ cardId: 'c1', condition: 'Near Mint' }), duplicateKey({ cardId: 'c1', condition: 'M' }));
  assert.equal(duplicateKey({ cardId: 'c1', language: 'en' }), duplicateKey({ cardId: 'c1' }));
  assert.equal(duplicateKey({ cardId: 'c1', foilState: 'Standard', reverse: true }), duplicateKey({ cardId: 'c1', foil_state: 'reverse' }));
  assert.notEqual(duplicateKey({ cardId: 'c1', condition: 'NM' }), duplicateKey({ cardId: 'c1', condition: 'PL' }));
  assert.notEqual(duplicateKey({ cardId: 'c1', condition: 'NM' }), duplicateKey({ cardId: 'c2', condition: 'NM' }));
  assert.equal(duplicateKey({ condition: 'NM' }), '');
});

test('a graded copy is keyed by its slab, so two graded copies never collapse', () => {
  const base = { cardId: 'c1', condition: 'NM' };
  assert.equal(
    duplicateKey({ ...base, graded: true, gradingCompany: 'PSA', grade: '10', certificationId: '1234' }),
    duplicateKey({ ...base, graded: true, grading_company: 'psa', certification_id: '1234' }),
  );
  assert.notEqual(
    duplicateKey({ ...base, graded: true, certificationId: '1234' }),
    duplicateKey({ ...base, graded: true, certificationId: '9999' }),
  );
  assert.notEqual(duplicateKey(base), duplicateKey({ ...base, graded: true, gradingCompany: 'PSA', grade: '10' }));
});

test('findCrossSourceDuplicates flags a scan copy against the connector copy of the same card', () => {
  const rows = [
    live({ id: 'scan', cardId: 'c1', condition: 'Poor', source: 'pokoin_scan_batch', quantityAvailable: 1 }),
    live({ id: 'conn', cardId: 'c1', condition: 'PO', source: 'pokoin_user_listing', cardrailsKey: true, quantityAvailable: 2 }),
  ];
  const flags = findCrossSourceDuplicates(rows);
  assert.deepEqual([...flags.keys()].sort(), ['conn', 'scan']);
  assert.deepEqual(flags.get('scan').others, [{ id: 'conn', origin: 'cardrails', quantity: 2 }]);
  assert.deepEqual(flags.get('scan').origins, ['pokoin', 'cardrails']);
  assert.deepEqual(flags.get('conn').others, [{ id: 'scan', origin: 'pokoin', quantity: 1 }]);
});

test('same-origin copies, dead rows and different slots are not duplicates', () => {
  const notLive = [
    live({ id: 'sold', cardId: 'c1', source: 'pokoin_scan_batch', status: 'sold' }),
    live({ id: 'zero', cardId: 'c1', source: 'cardtrader_seller_import', quantityAvailable: 0 }),
  ];
  assert.equal(findCrossSourceDuplicates(notLive).size, 0);

  const sameOrigin = [
    live({ id: 's1', cardId: 'c1', source: 'pokoin_scan_batch' }),
    live({ id: 's2', cardId: 'c1', source: 'pokoin_scan_batch' }),
  ];
  assert.equal(findCrossSourceDuplicates(sameOrigin).size, 0);

  const separateSlots = [
    live({ id: 'a', cardId: 'c1', source: 'pokoin_scan_batch', location: 'box-a·1·2' }),
    live({ id: 'b', cardId: 'c1', source: 'cardtrader_seller_import', location: 'box-a·1·3' }),
  ];
  assert.equal(findCrossSourceDuplicates(separateSlots).size, 0);

  // Without a card id nothing can be compared.
  assert.equal(findCrossSourceDuplicates([live({ id: 'x' }), live({ id: 'y', source: 'stock_csv_import' })]).size, 0);
});

test('existingDuplicatesFor reports the book copy of a card about to be listed', () => {
  const rows = [
    live({ id: 'ct', cardId: 'c1', condition: 'Poor', source: 'cardtrader_seller_import', quantityAvailable: 3 }),
    live({ id: 'scan', cardId: 'c1', condition: 'PO', source: 'pokoin_scan_batch' }),
    live({ id: 'other', cardId: 'c2', source: 'stock_csv_import' }),
  ];
  const candidate = { cardId: 'c1', condition: 'PO', location: 'box-b·2·2' };
  // Scan Desk assigns the new row's location itself, so a differing slot is no defence.
  assert.deepEqual(existingDuplicatesFor(rows, candidate).map((r) => r.id), ['ct']);
  assert.deepEqual(existingDuplicatesFor(rows, candidate, { origin: 'cardtrader' }).map((r) => r.id), ['scan']);
  assert.deepEqual(existingDuplicatesFor(rows, { cardId: 'c9', condition: 'NM' }), []);
  assert.deepEqual(existingDuplicatesFor(rows, { condition: 'NM' }), []);
});

test('describeOrigins sums copies per origin and lists them in filter order', () => {
  assert.equal(
    describeOrigins([
      { origin: 'cardtrader', quantity: 2 },
      { origin: 'cardrails', quantity: 1 },
      { origin: 'cardtrader', quantity: 3 },
    ]),
    'Card Rails (qty 1), CardTrader (qty 5)',
  );
  assert.equal(
    describeOrigins([{ source: 'stock_csv_import', quantityAvailable: 4 }, { cardId: 'c1', cardrailsKey: true, quantityAvailable: 1 }]),
    'Card Rails (qty 1), CSV import (qty 4)',
  );
  assert.equal(describeOrigins([]), '');
});

test('originFacets counts the origins present, in filter order', () => {
  const rows = [
    live({ id: '1', cardId: 'c1', source: 'pokoin_scan_batch' }),
    live({ id: '2', cardId: 'c2', source: 'pokoin_scan_batch' }),
    live({ id: '3', cardId: 'c3', source: 'pokoin_user_listing', cardrailsKey: true }),
    live({ id: '4', cardId: 'c4', source: 'cardtrader_seller_import' }),
  ];
  assert.deepEqual(originFacets(rows), [
    { id: 'pokoin', label: 'Pokoin', count: 2 },
    { id: 'cardrails', label: 'Card Rails', count: 1 },
    { id: 'cardtrader', label: 'CardTrader', count: 1 },
  ]);
  assert.deepEqual(originFacets([]), []);
});
