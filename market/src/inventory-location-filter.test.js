import test from 'node:test';
import assert from 'node:assert/strict';
import {
  boxPositionBuckets,
  extractBoxExtraGames,
  filterBoxStacks,
  filterInventoryRows,
  gamesOf,
  groupBoxStacks,
  INVENTORY_SORTS,
  inventoryFacets,
  locationBoxSuggestions,
  matchesLocationFilter,
  mergeBoxRows,
  normalizeLocationToken,
  sortInventoryRows,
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

test('multi-condition filter and extended PowerTools sort modes work on inventory rows', () => {
  const book = [
    { id: '1', cardName: 'Pikachu', setName: 'Base Set', setReleaseDate: '1999-01-09', collectorNumber: '58/102', rarity: 'Common', condition: 'NM', pricePkn: 150, location: 'BOX-B·1' },
    { id: '2', cardName: 'Charizard', setName: 'Base Set', setReleaseDate: '1999-01-09', collectorNumber: '4/102', rarity: 'Holo Rare', condition: 'SP', pricePkn: 1800, location: 'BOX-A·2' },
    { id: '3', cardName: 'Psyduck', setName: '151', setReleaseDate: '2023-09-22', collectorNumber: '#Illustration Rare | 175/165', condition: 'MP', pricePkn: 80, location: '' },
    { id: '4', cardName: 'Mewtwo', setName: 'Base Set', setReleaseDate: '1999-01-09', collectorNumber: '10/102', rarity: 'Rare', condition: 'Poor', pricePkn: 50, location: 'BOX-A·1' },
  ];
  assert.deepEqual(
    filterInventoryRows(book, { conditions: ['SP', 'MP'] }).map((r) => r.id),
    ['2', '3'],
  );
  // Single legacy string condition remains supported
  assert.deepEqual(
    filterInventoryRows(book, { condition: 'Poor' }).map((r) => r.id),
    ['4'],
  );
  // Extended sorts
  assert.ok(INVENTORY_SORTS.includes('collector-up'));
  assert.ok(INVENTORY_SORTS.includes('rarity-down'));
  assert.ok(INVENTORY_SORTS.includes('release-desc') === false && INVENTORY_SORTS.includes('release-down'));
  assert.ok(INVENTORY_SORTS.includes('diff-up'));
  assert.ok(INVENTORY_SORTS.includes('location-down'));

  assert.deepEqual(sortInventoryRows(book, 'name-desc').map((r) => r.id), ['3', '1', '4', '2']);
  assert.deepEqual(sortInventoryRows(book, 'collector-up').map((r) => r.id), ['2', '4', '1', '3']);
  assert.deepEqual(sortInventoryRows(book, 'collector-down').map((r) => r.id), ['3', '1', '4', '2']);
  assert.deepEqual(sortInventoryRows(book, 'rarity-up').map((r) => r.id), ['1', '4', '2', '3']);
  assert.deepEqual(sortInventoryRows(book, 'rarity-down').map((r) => r.id), ['3', '2', '4', '1']);
  assert.deepEqual(sortInventoryRows(book, 'release-down').map((r) => r.id), ['3', '2', '4', '1']);
  assert.deepEqual(sortInventoryRows(book, 'location-up').map((r) => r.id), ['4', '2', '1', '3']);
  assert.deepEqual(sortInventoryRows(book, 'location-down').map((r) => r.id), ['1', '2', '4', '3']);
  assert.deepEqual(sortInventoryRows(book, 'condition-up').map((r) => r.id), ['1', '2', '3', '4']);
  assert.deepEqual(sortInventoryRows(book, 'condition-down').map((r) => r.id), ['4', '3', '2', '1']);

  const comps = { '1': 100, '2': 2000, '3': 100, '4': null }; // 1: +50%, 2: -10%, 3: -20%, 4: null
  assert.deepEqual(
    sortInventoryRows(book, 'diff-up', { marketPriceOf: (r) => comps[r.id] }).map((r) => r.id),
    ['3', '2', '1', '4'],
  );
  assert.deepEqual(
    sortInventoryRows(book, 'diff-down', { marketPriceOf: (r) => comps[r.id] }).map((r) => r.id),
    ['1', '2', '3', '4'],
  );
});

test('2-part box positions, 3-part range filter, box buckets, and cross-game merge', () => {
  const mixed = [
    { id: 'a', cardName: 'Pikachu', location: 'FUOCOBOMBA 003·23', marketplaceGame: 'pokemon', quantityAvailable: 1 },
    { id: 'b', cardName: 'Forest', location: 'FUOCOBOMBA 003·24', marketplaceGame: 'magic', quantityAvailable: 2 },
    { id: 'c', cardName: 'Ranged', location: 'BOX A·3·5-9', marketplaceGame: 'pokemon', quantityAvailable: 1 },
    { id: 'd', cardName: 'HighPos', location: 'FUOCOBOMBA 003·9999', marketplaceGame: 'pokemon', quantityAvailable: 1 },
    { id: 'e', cardName: 'Unnumbered', location: 'FUOCOBOMBA 003', marketplaceGame: 'pokemon', quantityAvailable: 1 },
  ];
  const facets = inventoryFacets(mixed);
  const f3 = facets.boxes.find((b) => b.name === 'FUOCOBOMBA 003');
  assert.deepEqual(f3.positions.map((p) => p.position), [23, 24, 9999]);
  assert.deepEqual(f3.positionRange, { min: 23, max: 9999 });

  // 3-part range matches position inside 5-9
  assert.equal(matchesLocationFilter(mixed[2], 'BOX A·3·7'), true);
  assert.equal(matchesLocationFilter(mixed[2], 'BOX A·3·10'), false);

  // Position 9999 sorts before unnumbered slots
  const stacks = groupBoxStacks(mixed, 'FUOCOBOMBA 003');
  assert.deepEqual(stacks[0].postings.map((r) => r.id), ['a', 'b', 'd', 'e']);

  // filterBoxStacks filters by position, game, and text
  assert.deepEqual(filterBoxStacks(stacks, { position: 23 })[0].postings.map((r) => r.id), ['a']);
  assert.deepEqual(filterBoxStacks(stacks, { game: 'magic' })[0].postings.map((r) => r.id), ['b']);
  assert.deepEqual(filterBoxStacks(stacks, { query: 'forest' })[0].postings.map((r) => r.id), ['b']);

  // boxPositionBuckets uses exact chips when <= 24 and ranges when > 24
  const small = boxPositionBuckets(stacks, { maxChips: 24 });
  assert.equal(small.mode, 'chips');
  assert.deepEqual(small.items.map((i) => i.min), [23, 24, 9999]);
  const bigRows = Array.from({ length: 40 }, (_, i) => ({
    id: `r${i}`, cardName: `Card ${i}`, location: `BIG·${i + 1}`, quantityAvailable: 1,
  }));
  const big = boxPositionBuckets(groupBoxStacks(bigRows, 'BIG'), { maxChips: 24 });
  assert.equal(big.mode, 'ranges');
  assert.ok(big.items.length >= 4 && big.items.length <= 12);

  // extractBoxExtraGames and mergeBoxRows combine all TCGs cleanly
  assert.deepEqual(
    extractBoxExtraGames([{ game: 'pokemon' }, { game: 'magic' }, { game: 'riftbound' }, { game: 'magic' }], 'pokemon'),
    ['magic', 'riftbound'],
  );
  const merged = mergeBoxRows(
    [mixed[0], mixed[2]],
    { magic: [mixed[1]] },
    'FUOCOBOMBA 003',
    'pokemon',
  );
  assert.deepEqual(merged.map((r) => r.id), ['a', 'b']);
});

test('gamesOf counts per-TCG listings and filterInventoryRows narrows by game', () => {
  const mixed = [
    { id: '1', cardName: 'Marowak', marketplaceGame: 'pokemon' },
    { id: '2', cardName: 'Jinx', marketplaceGame: 'riftbound' },
    { id: '3', cardName: 'Kirito', marketplace_game: 'weiss_schwarz' },
    { id: '4', cardName: 'Pikachu' },
  ];
  assert.deepEqual(gamesOf(mixed), [
    { id: 'pokemon', count: 2 },
    { id: 'riftbound', count: 1 },
    { id: 'weiss_schwarz', count: 1 },
  ]);
  assert.deepEqual(filterInventoryRows(mixed, { game: 'riftbound' }).map((r) => r.id), ['2']);
  assert.deepEqual(filterInventoryRows(mixed, { game: 'weiss_schwarz' }).map((r) => r.id), ['3']);
  assert.deepEqual(filterInventoryRows(mixed, { game: 'pokemon' }).map((r) => r.id), ['1', '4']);
  assert.deepEqual(filterInventoryRows(mixed, { game: '' }).map((r) => r.id), ['1', '2', '3', '4']);
});
