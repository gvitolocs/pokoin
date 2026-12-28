import assert from 'node:assert/strict';
import test from 'node:test';
import { filterSearchCards } from './search-filters.js';

// A badge-evidenced move needs the facet plus a sold day on each side of the diff.
const evidence = { trendFacet: '1d:NM:EN', trendRecentDays: 1, trendBaselineDays: 1 };
const card = (id, extra = {}) => ({ id, name: id, ...extra });

test('filterSearchCards "movers" puts the biggest |pct| first, drops and rises alike', () => {
  const rows = [
    card('calm'),
    card('drop41', { trendPct: -41.56, ...evidence }),
    card('rise38', { trendPct: 38.46, ...evidence }),
    card('rise9', { trendPct: 9.1, ...evidence }),
  ];
  assert.deepEqual(
    filterSearchCards(rows, { sort: 'movers' }).map((row) => row.id),
    ['drop41', 'rise38', 'rise9', 'calm'],
  );
});

test('filterSearchCards "movers" keeps equal moves in the order they had', () => {
  const rows = [
    card('rise20', { trendPct: 20.4, ...evidence }),
    card('fall20', { trendPct: -20.4, ...evidence }),
  ];
  assert.deepEqual(
    filterSearchCards(rows, { sort: 'movers' }).map((row) => row.id),
    ['rise20', 'fall20'],
  );
  assert.deepEqual(
    filterSearchCards(rows.slice().reverse(), { sort: 'movers' }).map((row) => row.id),
    ['fall20', 'rise20'],
  );
});

test('filterSearchCards "movers" treats a value the badge would not show as missing', () => {
  const rows = [
    card('flat', { trendPct: 0, ...evidence }),
    card('unevidenced', { trendPct: 99 }),
    card('moved', { trendPct: 3.5, ...evidence }),
    card('plain'),
  ];
  assert.deepEqual(
    filterSearchCards(rows, { sort: 'movers' }).map((row) => row.id),
    ['moved', 'flat', 'unevidenced', 'plain'],
  );
});

test('filterSearchCards "movers" keeps the loaded list when nothing moved', () => {
  const rows = [card('a'), card('b'), card('c')];
  assert.deepEqual(
    filterSearchCards(rows, { sort: 'movers' }).map((row) => row.id),
    ['a', 'b', 'c'],
  );
});

test('filterSearchCards orders "movers" after the print filter narrowed the rows', () => {
  const rows = [
    card('jpRise', { nationality: 'japanese', trendPct: 5, ...evidence }),
    card('westDrop', { nationality: 'western', trendPct: -40, ...evidence }),
    card('westPlain', { nationality: 'western' }),
  ];
  assert.deepEqual(
    filterSearchCards(rows, { sort: 'movers', print: 'western' }).map((row) => row.id),
    ['westDrop', 'westPlain'],
  );
});
