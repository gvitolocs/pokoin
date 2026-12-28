import test from 'node:test';
import assert from 'node:assert/strict';
import { cardsForPrint } from './search-print.js';
import { filterSuggestByPrintLang, rowPrintBucket } from './print-filter.js';
import { printingMatchesPrintLang } from './print-bucket.js';

const PRINTS = ['all', 'western', 'japanese', 'chinese'];

/** The two tins of the report: one filed on the product shelf, one on the card set. */
const PRODUCT_TIN = {
  id: 'v450001',
  name: 'Mega Forces Tins: Mega Darkrai ex Tin',
  set: 'Mega Evolution Products',
  nationality: 'product',
};
const WESTERN_TIN = {
  id: 'v450002',
  name: 'Mega Forces Tins: Mega Nihilego ex Tin',
  set: 'Mega Evolution',
  nationality: 'western',
};
const JAPANESE_ROW = { id: 'v450003', name: 'Charizard ex', set: 'Mega Evolution', nationality: 'japanese' };
const CHINESE_ROW = { id: 'v450004', name: 'Charizard ex', set: 'Mega Evolution', nationality: 'chinese' };
/** A blank nationality on a known set: the expansion table still classifies it. */
const WESTERN_SET_ROW = { id: 'v450005', name: 'Pikachu', set: 'Base Set', nationality: '' };
/** A blank nationality on the product shelf: the row says nothing, so it stays unknown. */
const BLANK_PRODUCT_ROW = { id: 'v450006', name: 'Mega Darkrai ex Tin', set: 'Mega Evolution Products', nationality: '' };
const UNKNOWN_ROW = { id: 'v450007', name: 'Charizard ex', set: 'Not A Real Set', nationality: 'unknown' };

const keep = (row, print) => cardsForPrint([row], print).some((card) => card.id === row.id);

test('a sealed product row is the western print', () => {
  assert.equal(rowPrintBucket(PRODUCT_TIN), 'western');
});

test('the rows that already had a bucket keep it', () => {
  assert.equal(rowPrintBucket(WESTERN_TIN), 'western');
  assert.equal(rowPrintBucket(JAPANESE_ROW), 'japanese');
  assert.equal(rowPrintBucket(CHINESE_ROW), 'chinese');
  assert.equal(rowPrintBucket(WESTERN_SET_ROW), 'western');
  assert.equal(rowPrintBucket(UNKNOWN_ROW), 'unknown');
  assert.equal(rowPrintBucket(BLANK_PRODUCT_ROW), 'unknown', 'the shelf a blank row sits on is not its own word');
});

test('a product row shows under All prints and Western print, and under nothing else', () => {
  const shown = Object.fromEntries(PRINTS.map((print) => [print, keep(PRODUCT_TIN, print)]));
  assert.deepEqual(shown, { all: true, western: true, japanese: false, chinese: false });
});

test('a western row shows under All prints and Western print, and under nothing else', () => {
  const shown = Object.fromEntries(PRINTS.map((print) => [print, keep(WESTERN_TIN, print)]));
  assert.deepEqual(shown, { all: true, western: true, japanese: false, chinese: false });
});

test('a japanese row shows under All prints and Japanese print only', () => {
  const shown = Object.fromEntries(PRINTS.map((print) => [print, keep(JAPANESE_ROW, print)]));
  assert.deepEqual(shown, { all: true, western: false, japanese: true, chinese: false });
});

test('a chinese row shows under All prints and Chinese print only', () => {
  const shown = Object.fromEntries(PRINTS.map((print) => [print, keep(CHINESE_ROW, print)]));
  assert.deepEqual(shown, { all: true, western: false, japanese: false, chinese: true });
});

test('a blank-nationality row shows under All prints only', () => {
  const blank = { id: 'v450008', name: 'Charizard ex', set: 'Not A Real Set', nationality: '' };
  const shown = Object.fromEntries(PRINTS.map((print) => [print, keep(blank, print)]));
  assert.deepEqual(shown, { all: true, western: false, japanese: false, chinese: false });
});

test('a blank row on the product shelf is still no bucket', () => {
  const shown = Object.fromEntries(PRINTS.map((print) => [print, keep(BLANK_PRODUCT_ROW, print)]));
  assert.deepEqual(shown, { all: true, western: false, japanese: false, chinese: false });
});

test('the product tin leads the tins of the card set instead of vanishing', () => {
  const rows = [PRODUCT_TIN, WESTERN_TIN, JAPANESE_ROW, CHINESE_ROW];
  assert.deepEqual(
    cardsForPrint(rows, 'western').map((row) => row.id),
    [PRODUCT_TIN.id, WESTERN_TIN.id],
  );
  assert.deepEqual(cardsForPrint(rows, 'all').map((row) => row.id), rows.map((row) => row.id));
  assert.deepEqual(cardsForPrint(rows, 'japanese').map((row) => row.id), [JAPANESE_ROW.id]);
  assert.deepEqual(cardsForPrint(rows, 'chinese').map((row) => row.id), [CHINESE_ROW.id]);
});

test('the dropdown filter agrees with the results page', () => {
  const rows = [PRODUCT_TIN, WESTERN_TIN, JAPANESE_ROW, CHINESE_ROW, BLANK_PRODUCT_ROW];
  for (const print of PRINTS) {
    const groups = filterSuggestByPrintLang([{ name: 'Mega Forces', printings: rows.slice() }], print);
    assert.deepEqual(
      (groups[0]?.printings || []).map((row) => row.id),
      cardsForPrint(rows, print).map((row) => row.id),
      `${print}: popup and page list the same rows`,
    );
  }
});

test('a name stub the popup is still filling stays in every chip', () => {
  const stub = { id: 'live:mega darkrai', name: 'Mega Darkrai ex', nationality: 'product' };
  for (const print of PRINTS) {
    assert.equal(printingMatchesPrintLang(stub, print), true, print);
  }
});
