import test from 'node:test';
import assert from 'node:assert/strict';
import {
  filterInventoryRows,
  inventoryFacets,
  locationBoxSuggestions,
  matchesLocationFilter,
  normalizeLocationToken,
  sumInventoryValuePkn,
} from './inventory-listings.js';

const ROWS = [
  { id: '1', cardName: 'Dark Jolteon', location: 'FUOCOBOME · 28', pricePkn: 416, quantityAvailable: 2 },
  { id: '2', cardName: 'Slugma', location: 'FUOCOBOME · 1-26', pricePkn: 200, quantityAvailable: 1 },
  { id: '3', cardName: 'Wartortle', location: 'VINTAGE-A · 4', pricePkn: 1454, quantityAvailable: 1 },
  { id: '4', cardName: 'Pupitar', location: '', pricePkn: 22, quantityAvailable: 3 },
];

test('location filter folds separators so FUOCOBOME-28 finds FUOCOBOME · 28', () => {
  assert.equal(normalizeLocationToken('FUOCOBOME · 28'), normalizeLocationToken('FUOCOBOME-28'));
  assert.deepEqual(
    filterInventoryRows(ROWS, { location: 'FUOCOBOME-28' }).map((r) => r.id),
    ['1'],
  );
  assert.deepEqual(
    filterInventoryRows(ROWS, { query: 'FUOCOBOME-28' }).map((r) => r.id),
    ['1'],
  );
});

test('location filter supports PowerTools OR (;), negation (!), and empty ("") syntax', () => {
  assert.deepEqual(
    filterInventoryRows(ROWS, { location: 'FUOCOBOME-28; VINTAGE' }).map((r) => r.id),
    ['1', '3'],
  );
  assert.deepEqual(
    filterInventoryRows(ROWS, { location: '!FUOCOBOME' }).map((r) => r.id),
    ['3', '4'],
  );
  assert.deepEqual(
    filterInventoryRows(ROWS, { location: '""' }).map((r) => r.id),
    ['4'],
  );
  assert.equal(matchesLocationFilter(ROWS[0], 'fuocobome'), true);
});

test('inventoryFacets exposes distinct boxes and slots, and sumInventoryValuePkn sums qty * price', () => {
  const facets = inventoryFacets(ROWS);
  assert.ok(facets.locations.includes('FUOCOBOME'));
  assert.ok(facets.locations.includes('FUOCOBOME · 28'));
  assert.equal(sumInventoryValuePkn([ROWS[0], ROWS[1]]), 416 * 2 + 200);
});

test('structured box·stack filter matches exact stack and does not bleed into stack 10+', () => {
  const stackRows = [
    { id: 'a', location: 'megaevoluzionietb·1·1' },
    { id: 'b', location: 'megaevoluzionietb·1·12' },
    { id: 'c', location: 'megaevoluzionietb·10·1' },
    { id: 'd', location: 'megaevoluzionietb·16·17' },
    { id: 'e', location: 'etb-collection' },
    { id: 'f', location: '' },
  ];
  assert.deepEqual(
    filterInventoryRows(stackRows, { location: 'megaevoluzionietb·1' }).map((r) => r.id),
    ['a', 'b'],
  );
  assert.deepEqual(
    filterInventoryRows(stackRows, { location: 'megaevoluzionietb·10' }).map((r) => r.id),
    ['c'],
  );
  assert.deepEqual(
    filterInventoryRows(stackRows, { location: 'megaevoluzionietb·1·12' }).map((r) => r.id),
    ['b'],
  );
  const facets = inventoryFacets(stackRows);
  assert.equal(facets.unlocatedCount, 1);
  assert.deepEqual(facets.boxes.map((b) => [b.name, b.count]), [
    ['megaevoluzionietb', 4],
    ['etb-collection', 1],
  ]);
  assert.deepEqual(facets.boxes[0].stacks, [
    { stack: 1, count: 2 },
    { stack: 10, count: 1 },
    { stack: 16, count: 1 },
  ]);
  assert.deepEqual(facets.boxes[1].stacks, []);
  assert.deepEqual(locationBoxSuggestions(facets.boxes, '').map((b) => b.name), ['megaevoluzionietb', 'etb-collection']);
  assert.deepEqual(locationBoxSuggestions(facets.boxes, 'etb; !mega').map((b) => b.name), ['megaevoluzionietb']);
});
