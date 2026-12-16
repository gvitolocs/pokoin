import assert from 'node:assert/strict';
import test from 'node:test';

import {
  compareCollectorNumbers,
  compareLocationValues,
  comparePriceDiff,
  compareRarities,
  compareSetRelease,
  extractCollectorNumber,
  extractRarityLabel,
  priceDiffPercent,
  rarityTierRank,
} from './card-sort-fields.js';

test('extractCollectorNumber and compareCollectorNumbers handle Pokémon rarity prefixes and numeric order', () => {
  assert.equal(extractCollectorNumber('#Illustration Rare | 209/193'), '209/193');
  assert.equal(extractCollectorNumber('004/102'), '004/102');
  const raw = ['#Illustration Rare | 209/193', '58/102', '4/102', 'SV012', '', '10/102'];
  const asc = [...raw].sort((a, b) => compareCollectorNumbers(a, b, 'asc'));
  assert.deepEqual(asc, ['4/102', '10/102', '58/102', '#Illustration Rare | 209/193', 'SV012', '']);
  const desc = [...raw].sort((a, b) => compareCollectorNumbers(a, b, 'desc'));
  assert.deepEqual(desc, ['SV012', '#Illustration Rare | 209/193', '58/102', '10/102', '4/102', '']);
});

test('extractRarityLabel and compareRarities rank common to overnumbered/secret with blanks last', () => {
  const rows = [
    { id: 'u', rarity: 'Uncommon' },
    { id: 'ir', collectorNumber: '#Illustration Rare | 209/193' },
    { id: 'c', rarity: 'Common' },
    { id: 'ov', rarity: 'Overnumbered' },
    { id: 'none', rarity: 'Card', collectorNumber: '12/100' },
  ];
  assert.equal(extractRarityLabel(rows[1]), 'Illustration Rare');
  assert.equal(extractRarityLabel(rows[4]), '');
  assert.ok(rarityTierRank(rows[2]) < rarityTierRank(rows[0]));
  assert.ok(rarityTierRank(rows[1]) < rarityTierRank(rows[3]));

  assert.deepEqual(
    [...rows].sort((a, b) => compareRarities(a, b, 'asc')).map((r) => r.id),
    ['c', 'u', 'ir', 'ov', 'none'],
  );
  assert.deepEqual(
    [...rows].sort((a, b) => compareRarities(a, b, 'desc')).map((r) => r.id),
    ['ov', 'ir', 'u', 'c', 'none'],
  );
});

test('compareSetRelease prefers releaseDate, then expansionSort, then setName, with blanks last', () => {
  const dated = [
    { id: 'sv', setReleaseDate: '2023-03-31', setName: 'Scarlet & Violet' },
    { id: 'base', setReleaseDate: '1999-01-09', setName: 'Base Set' },
    { id: '151', setReleaseDate: '2023-09-22', setName: '151' },
  ];
  assert.deepEqual(
    [...dated].sort((a, b) => compareSetRelease(a, b, 'asc')).map((r) => r.id),
    ['base', 'sv', '151'],
  );
  assert.deepEqual(
    [...dated].sort((a, b) => compareSetRelease(a, b, 'desc')).map((r) => r.id),
    ['151', 'sv', 'base'],
  );

  const ordered = [
    { id: 'b', expansionSort: 20, setName: 'Z Set' },
    { id: 'a', expansionSort: 10, setName: 'A Set' },
    { id: 'c', setName: '' },
  ];
  assert.deepEqual(
    [...ordered].sort((a, b) => compareSetRelease(a, b, 'asc')).map((r) => r.id),
    ['a', 'b', 'c'],
  );
});

test('comparePriceDiff sorts by percentage delta and keeps missing comps last in both directions', () => {
  assert.equal(Math.round(priceDiffPercent(120, 100)), 20);
  assert.equal(Math.round(priceDiffPercent(80, 100)), -20);
  assert.equal(priceDiffPercent(100, null), null);
  const rows = [
    { id: 'over', ask: 150, mkt: 100 }, // +50%
    { id: 'under', ask: 80, mkt: 100 }, // -20%
    { id: 'none', ask: 200, mkt: null },
    { id: 'match', ask: 100, mkt: 100 }, // 0%
  ];
  assert.deepEqual(
    [...rows].sort((a, b) => comparePriceDiff(a.ask, a.mkt, b.ask, b.mkt, 'asc')).map((r) => r.id),
    ['under', 'match', 'over', 'none'],
  );
  assert.deepEqual(
    [...rows].sort((a, b) => comparePriceDiff(a.ask, a.mkt, b.ask, b.mkt, 'desc')).map((r) => r.id),
    ['over', 'match', 'under', 'none'],
  );
});

test('compareLocationValues sorts naturally by box+stack+slot and keeps blanks last even on desc', () => {
  const locs = ['BOX-10·1·2', '', 'BOX-2·1·5', 'BOX-2·1·1'];
  assert.deepEqual(
    [...locs].sort((a, b) => compareLocationValues(a, b, { dir: 'asc' })),
    ['BOX-2·1·1', 'BOX-2·1·5', 'BOX-10·1·2', ''],
  );
  assert.deepEqual(
    [...locs].sort((a, b) => compareLocationValues(a, b, { dir: 'desc' })),
    ['BOX-10·1·2', 'BOX-2·1·5', 'BOX-2·1·1', ''],
  );
});
