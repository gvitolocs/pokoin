import test from 'node:test';
import assert from 'node:assert/strict';
import {
  filterInventoryRows,
  inventoryFacets,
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
