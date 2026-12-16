import assert from 'node:assert/strict';
import test from 'node:test';

import {
  DEFAULT_SCAN_SORT,
  parseScanSort,
  readScanSort,
  scanSortOptions,
  scanSortValue,
  sortScanRows,
  toggleScanSort,
  writeScanSort,
} from './sort.js';

const rows = [
  {
    id: 'r1',
    cardName: 'Pikachu',
    setName: 'Base Set',
    collectorNumber: '58/102',
    language: 'EN',
    condition: 'SP',
    foilState: 'standard',
    firstEdition: false,
    signed: false,
    altered: false,
    location: 'BOX-B',
    quantity: 1,
    pricePkn: 420,
    status: 'active',
    recognitionState: 'matched',
  },
  {
    id: 'r2',
    cardName: 'Charizard',
    setName: 'Base Set',
    collectorNumber: '4/102',
    language: 'JP',
    condition: 'NM',
    foilState: 'holo',
    firstEdition: true,
    signed: false,
    altered: false,
    location: 'BOX-A',
    quantity: 2,
    pricePkn: 1800,
    status: 'active',
    recognitionState: 'manual',
  },
  {
    id: 'r3',
    cardName: 'Psyduck',
    setName: '151',
    collectorNumber: '175/165',
    language: 'IT',
    condition: 'Poor',
    foilState: 'reverse',
    firstEdition: false,
    signed: true,
    altered: false,
    location: 'BOX-A',
    quantity: 5,
    pricePkn: null,
    status: 'active',
    recognitionState: 'matched',
  },
  {
    id: 'r4',
    cardName: 'Mewtwo',
    setName: 'Base Set',
    collectorNumber: '10/102',
    language: 'EN',
    condition: 'MP',
    foilState: 'standard',
    firstEdition: false,
    signed: false,
    altered: false,
    location: '',
    quantity: 1,
    pricePkn: null,
    status: 'active',
    recognitionState: 'unmatched',
  },
];

const ids = (list) => list.map((r) => r.id);

test('default sort is newest-first (# desc) and never mutates storageList', () => {
  const before = ids(rows);
  assert.deepEqual(ids(sortScanRows(rows, DEFAULT_SCAN_SORT)), ['r4', 'r3', 'r2', 'r1']);
  assert.deepEqual(ids(sortScanRows(rows, { field: 'order', dir: 'asc' })), ['r1', 'r2', 'r3', 'r4']);
  assert.deepEqual(ids(rows), before);
});

test('sorts by Card, Set/#, Language, Condition grade, Finish, Flags, Location+slot, Qty, Pricing, State', () => {
  assert.deepEqual(ids(sortScanRows(rows, { field: 'card', dir: 'asc' })), ['r2', 'r4', 'r1', 'r3']);
  assert.deepEqual(ids(sortScanRows(rows, { field: 'card', dir: 'desc' })), ['r3', 'r1', 'r4', 'r2']);

  // Set/# uses natural collector number order (4/102 before 10/102 before 58/102).
  assert.deepEqual(ids(sortScanRows(rows, { field: 'set', dir: 'asc' })), ['r3', 'r2', 'r4', 'r1']);

  assert.deepEqual(ids(sortScanRows(rows, { field: 'language', dir: 'asc' })), ['r4', 'r1', 'r3', 'r2']);
  assert.deepEqual(ids(sortScanRows(rows, { field: 'condition', dir: 'asc' })), ['r2', 'r1', 'r4', 'r3']);
  assert.deepEqual(ids(sortScanRows(rows, { field: 'condition', dir: 'desc' })), ['r3', 'r4', 'r1', 'r2']);

  assert.deepEqual(ids(sortScanRows(rows, { field: 'finish', dir: 'asc' })), ['r4', 'r1', 'r2', 'r3']);
  assert.deepEqual(ids(sortScanRows(rows, { field: 'flags', dir: 'desc' })), ['r2', 'r3', 'r4', 'r1']);

  const slots = new Map([
    ['r2', { start: 12, end: 13 }],
    ['r3', { start: 3, end: 7 }],
    ['r1', { start: 1, end: 1 }],
  ]);
  // BOX-A slot 3 before BOX-A slot 12 before BOX-B before empty location.
  assert.deepEqual(ids(sortScanRows(rows, { field: 'location', dir: 'asc' }, { slots })), ['r3', 'r2', 'r1', 'r4']);

  assert.deepEqual(ids(sortScanRows(rows, { field: 'quantity', dir: 'desc' })), ['r3', 'r2', 'r4', 'r1']);

  const labels = { r1: 'Suggested', r2: 'Base Set holos', r3: 'Undercut 5%', r4: 'None' };
  assert.deepEqual(
    ids(sortScanRows(rows, { field: 'pricing', dir: 'asc' }, { pricingLabelOf: (r) => labels[r.id] })),
    ['r2', 'r4', 'r1', 'r3'],
  );

  assert.deepEqual(
    ids(sortScanRows(rows, { field: 'state', dir: 'asc' }, { problemOf: (r) => (r.id === 'r4' ? 'no_printing' : '') })),
    ['r4', 'r2', 'r1', 'r3'],
  );
});

test('price asc puts unpriced red misses first; price desc puts highest prices first; unpriced puts misses first', () => {
  const reasonOf = (r) => (r.id === 'r3' ? 'CardTrader has no price for this card' : '');
  // Price desc: Charizard (1800) → Pikachu (420) → red miss Psyduck → on-load Mewtwo
  assert.deepEqual(ids(sortScanRows(rows, { field: 'price', dir: 'desc' }, { reasonOf })), ['r2', 'r1', 'r3', 'r4']);
  // Price asc: red miss Psyduck → on-load Mewtwo → Pikachu (420) → Charizard (1800)
  assert.deepEqual(ids(sortScanRows(rows, { field: 'price', dir: 'asc' }, { reasonOf })), ['r3', 'r4', 'r1', 'r2']);
  // Unpriced first: red miss Psyduck → on-load Mewtwo → priced high-to-low (Charizard → Pikachu)
  assert.deepEqual(ids(sortScanRows(rows, { field: 'unpriced', dir: 'asc' }, { reasonOf })), ['r3', 'r4', 'r2', 'r1']);
});

test('toggleScanSort flips active column and picks natural direction on new column', () => {
  const s1 = toggleScanSort(DEFAULT_SCAN_SORT, 'price');
  assert.deepEqual(s1, { field: 'price', dir: 'desc' });
  const s2 = toggleScanSort(s1, 'price');
  assert.deepEqual(s2, { field: 'price', dir: 'asc' });
  const s3 = toggleScanSort(s2, 'card');
  assert.deepEqual(s3, { field: 'card', dir: 'asc' });
  const s4 = toggleScanSort(DEFAULT_SCAN_SORT, 'order');
  assert.deepEqual(s4, { field: 'order', dir: 'asc' });
});

test('persistence round-trip and collection-mode fallback', () => {
  const mem = new Map();
  const store = { getItem: (k) => mem.get(k) ?? null, setItem: (k, v) => mem.set(k, v) };
  assert.deepEqual(readScanSort(store), DEFAULT_SCAN_SORT);
  writeScanSort(store, { field: 'price', dir: 'asc' });
  assert.deepEqual(readScanSort(store), { field: 'price', dir: 'asc' });
  assert.equal(scanSortValue({ field: 'price', dir: 'asc' }, { isCollection: true }), 'order:desc');
  assert.deepEqual(parseScanSort('invalid:weird'), DEFAULT_SCAN_SORT);
  assert.equal(scanSortOptions({ isCollection: true }).some((o) => o.value.startsWith('price:')), false);
  assert.equal(scanSortOptions({ isCollection: true }).some((o) => o.value.startsWith('diff:')), false);
  assert.equal(scanSortOptions({ isCollection: false }).some((o) => o.value === 'unpriced:asc'), true);
  assert.equal(scanSortOptions({ isCollection: false }).some((o) => o.value === 'collector:asc'), true);
  assert.equal(scanSortOptions({ isCollection: false }).some((o) => o.value === 'rarity:desc'), true);
  assert.equal(scanSortOptions({ isCollection: false }).some((o) => o.value === 'release:desc'), true);
  assert.equal(scanSortOptions({ isCollection: false }).some((o) => o.value === 'diff:desc'), true);
  assert.equal(scanSortOptions({ isCollection: false }).some((o) => o.value === 'location:desc'), true);
});

test('sorts by Collector No., Rarity, Set release, % Diff, and Location desc with blanks last', () => {
  const rich = [
    { id: 'a', cardName: 'Pikachu', setName: 'Base Set', setReleaseDate: '1999-01-09', collectorNumber: '58/102', rarity: 'Common', location: 'BOX-B', pricePkn: 120 },
    { id: 'b', cardName: 'Charizard', setName: 'Base Set', setReleaseDate: '1999-01-09', collectorNumber: '4/102', rarity: 'Holo Rare', location: 'BOX-A', pricePkn: 1800 },
    { id: 'c', cardName: 'Psyduck', setName: '151', setReleaseDate: '2023-09-22', collectorNumber: '#Illustration Rare | 175/165', location: '', pricePkn: 90 },
  ];
  assert.deepEqual(ids(sortScanRows(rich, { field: 'collector', dir: 'asc' })), ['b', 'a', 'c']);
  assert.deepEqual(ids(sortScanRows(rich, { field: 'collector', dir: 'desc' })), ['c', 'a', 'b']);
  assert.deepEqual(ids(sortScanRows(rich, { field: 'rarity', dir: 'asc' })), ['a', 'b', 'c']);
  assert.deepEqual(ids(sortScanRows(rich, { field: 'rarity', dir: 'desc' })), ['c', 'b', 'a']);
  assert.deepEqual(ids(sortScanRows(rich, { field: 'release', dir: 'asc' })), ['b', 'a', 'c']);
  assert.deepEqual(ids(sortScanRows(rich, { field: 'release', dir: 'desc' })), ['c', 'b', 'a']);
  assert.deepEqual(ids(sortScanRows(rich, { field: 'location', dir: 'desc' })), ['a', 'b', 'c']);

  const comps = { a: 100, b: 2000, c: null }; // a: +20%, b: -10%, c: no comp
  assert.deepEqual(
    ids(sortScanRows(rich, { field: 'diff', dir: 'asc' }, { marketPriceOf: (r) => comps[r.id] })),
    ['b', 'a', 'c'],
  );
  assert.deepEqual(
    ids(sortScanRows(rich, { field: 'diff', dir: 'desc' }, { marketPriceOf: (r) => comps[r.id] })),
    ['a', 'b', 'c'],
  );
});
