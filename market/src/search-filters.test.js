import assert from 'node:assert/strict';
import test from 'node:test';
import { filterExpansionCards } from './expansion-filters.js';
import { filterSearchCards, isSetDeskCard, setDeskRows } from './search-filters.js';

// A badge-evidenced move needs the facet plus a sold day on each side of the diff.
const evidence = { trendFacet: '1d:NM:EN', trendRecentDays: 1, trendBaselineDays: 1 };
const card = (id, extra = {}) => ({ id, name: id, ...extra });

/** A set-desk row as the expansion page sends it: a stamped single with a printed n/m. */
const setCard = (name, extra = {}) => ({
  id: name,
  name,
  set_name: 'Skyridge',
  card_number: '123/182',
  item_kind: 'single',
  product_type: 'card',
  ...extra,
});

/** The oversized printing of the same card: its own row, its own page, its own tile label. */
const jumboCard = (name, extra = {}) => setCard(name, {
  card_number: 'Jumbo Oversized | 183/182',
  product_type: 'jumbo',
  ...extra,
});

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

// ------------------------------------------------------- oversized cards and the set desk

test('an oversized card is not part of a set page, while the rails and lists drop it too', () => {
  const rows = [
    setCard('Pikachu', { card_number: '001/182' }),
    jumboCard('Charizard'),
    setCard('Blastoise', { card_number: '002/182' }),
  ];
  assert.equal(isSetDeskCard(rows[1]), false, 'the shared predicate is what keeps it out of the rails and lists');
  assert.deepEqual(setDeskRows(rows).map((row) => row.name), ['Pikachu', 'Blastoise']);
  assert.deepEqual(filterExpansionCards(rows).map((row) => row.name), ['Pikachu', 'Blastoise']);
});

test('a set whose cards are all oversized keeps them, so its page is not empty', () => {
  const rows = [jumboCard('Charizard')];
  assert.deepEqual(setDeskRows(rows).map((row) => row.name), ['Charizard']);
  assert.deepEqual(filterExpansionCards(rows).map((row) => row.name), ['Charizard']);
});

test('setDeskRows rescues oversized cards only, never the merch a set desk already dropped', () => {
  const rows = [setCard('Booster Box', { card_number: '', product_type: 'product' })];
  assert.deepEqual(setDeskRows(rows), []);
  assert.deepEqual(filterExpansionCards(rows), []);
});

test('the search rows keep an oversized card, with its own tile and label', () => {
  const rows = [setCard('Pikachu'), jumboCard('Charizard')];
  assert.deepEqual(filterSearchCards(rows).map((row) => row.name), ['Pikachu', 'Charizard']);
});

// ------------------------------------------------------------------- price order

test('the set desk price order follows the tile: ask, else "Last sold", unpriced last, ties by number', () => {
  // The payload arrives in the API's `card_id desc` order, so a tie can only be
  // settled by the stored set position, never by where a row happened to land.
  const rows = [
    setCard('Entei', { set_order: 6, price: 4000 }),
    setCard('Suicune', { set_order: 5, medianSoldEur: 1.5 }),
    setCard('Mewtwo', { set_order: 2, askListingId: 'l2', askPricePkn: 900 }),
    setCard('Dunsparce', { set_order: 3 }),
    setCard('Lugia', { set_order: 1, askListingId: 'l1', askPricePkn: 500 }),
    setCard('Raikou', { set_order: 4, medianSoldEur: 1.5 }),
  ];
  assert.deepEqual(
    filterExpansionCards(rows, { sort: 'price-asc' }).map((row) => row.name),
    ['Raikou', 'Suicune', 'Lugia', 'Mewtwo', 'Dunsparce', 'Entei'],
  );
  assert.deepEqual(
    filterExpansionCards(rows, { sort: 'price-desc' }).map((row) => row.name),
    ['Mewtwo', 'Lugia', 'Raikou', 'Suicune', 'Dunsparce', 'Entei'],
  );
  assert.deepEqual(rows.map((row) => row.name), ['Entei', 'Suicune', 'Mewtwo', 'Dunsparce', 'Lugia', 'Raikou']);
});

test('a price that arrives late settles the order when the priced payload replaces the rows', () => {
  const loaded = [setCard('Lugia'), setCard('Raikou', { medianSoldEur: 1.5 })];
  assert.deepEqual(
    filterExpansionCards(loaded, { sort: 'price-asc' }).map((row) => row.name),
    ['Raikou', 'Lugia'],
  );
  // The desk swaps in the asks it read after the cards; only then does the order move.
  const priced = [
    setCard('Lugia', { askListingId: 'l1', askPricePkn: 40 }),
    setCard('Raikou', { medianSoldEur: 1.5 }),
  ];
  assert.deepEqual(
    filterExpansionCards(priced, { sort: 'price-asc' }).map((row) => row.name),
    ['Lugia', 'Raikou'],
  );
});

test('filterSearchCards orders price by the tile figure too, so search and the species desk agree', () => {
  const rows = [
    card('sold', { medianSoldEur: 1.5 }),
    card('none', { price: 4000 }),
    card('ask', { askListingId: 'a1', askPricePkn: 500 }),
    card('cheap', { askListingId: 'a2', askPricePkn: 60 }),
  ];
  assert.deepEqual(
    filterSearchCards(rows, { sort: 'price-asc' }).map((row) => row.id),
    ['cheap', 'sold', 'ask', 'none'],
  );
  assert.deepEqual(
    filterSearchCards(rows, { sort: 'price-desc' }).map((row) => row.id),
    ['ask', 'sold', 'cheap', 'none'],
  );
});
