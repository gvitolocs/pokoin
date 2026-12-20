import assert from 'node:assert/strict';
import test from 'node:test';
import { filterSatelliteRows, satelliteQueryTokens } from './live-suggest-filter.js';

test('satelliteQueryTokens normalizes punctuation and deduplicates', () => {
  assert.deepEqual(satelliteQueryTokens('039 vet'), ['039', 'vet']);
  assert.deepEqual(satelliteQueryTokens('OP-01 Luffy op-01'), ['op01', 'luffy']);
});

test('filterSatelliteRows instantly narrows cached rows by number and name prefix', () => {
  const rows = [
    { id: '1', name: 'Veteran Swordsmith', set: 'Magic 2010', number: '039' },
    { id: '2', name: 'Vanguard Shield', set: 'Magic 2010', number: '039' },
    { id: '3', name: 'Veteran Explorer', set: 'Weatherlight', number: '140' },
  ];
  assert.deepEqual(
    filterSatelliteRows(rows, '039 vet').map((r) => r.id),
    ['1'],
  );
  assert.deepEqual(
    filterSatelliteRows(rows, '039 v').map((r) => r.id),
    ['1', '2'],
  );
  assert.deepEqual(filterSatelliteRows(rows, '039 zzz'), []);
});
