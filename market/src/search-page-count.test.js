import test from 'node:test';
import assert from 'node:assert/strict';
import { filtersPrintInBrowser, searchPageCount } from './search-page-count.js';

const row = (nationality, id) => ({ id: id || `v${nationality}`, name: 'Thing', set: 'Mega Evolution', nationality });
const rows = (nationality, count) => Array.from({ length: count }, (_, index) => row(nationality, `${nationality}${index}`));
const page = ({ cards = [], total = null, hasMore = false, query = 'mega forces' } = {}) => ({ cards, total, hasMore, query });

const FOUR_PRINTS = ['all', 'western', 'japanese', 'chinese'];

test('a chip that is answered on the wire never narrows the window here', () => {
  for (const print of ['', undefined, null, 'all', 'ALL']) {
    assert.equal(filtersPrintInBrowser(print, 'pokemon'), false, String(print));
  }
  assert.equal(filtersPrintInBrowser('western', 'pokemon'), true);
  // A game whose listings alone carry the edition asks the server (print-config.js).
  assert.equal(filtersPrintInBrowser('chinese', 'riftbound'), false);
  assert.equal(filtersPrintInBrowser('japanese', 'one_piece'), true);
  assert.equal(filtersPrintInBrowser('japanese', 'yugioh'), true);
});

test('no answered page is no number', () => {
  assert.equal(searchPageCount({ printLang: 'all' }), null);
  assert.equal(searchPageCount({ payload: null, printLang: 'western' }), null);
});

test('the results-page total is the footer number when nothing is filtered here', () => {
  const payload = page({ cards: rows('western', 20), total: 247, hasMore: true });
  assert.equal(searchPageCount({ payload, printLang: 'all', shownRows: 20 }), 247);
  // The same page under a game whose chip the server answered.
  assert.equal(searchPageCount({ payload, printLang: 'chinese', gameId: 'riftbound', shownRows: 10 }), 247);
});

test('a total below the rows on screen is no number at all', () => {
  // The reported Singles case: three rows counted under a list of six.
  const payload = page({ cards: rows('western', 3), total: 3 });
  assert.equal(searchPageCount({ payload, printLang: 'all', shownRows: 6 }), null);
  // The reported Product case: nothing counted under a list of seven.
  assert.equal(searchPageCount({ payload: page({ total: 0 }), printLang: 'all', shownRows: 7 }), null);
  // Equal is not below: the page opens on exactly what the popup lists.
  assert.equal(searchPageCount({ payload: page({ total: 6 }), printLang: 'all', shownRows: 6 }), 6);
});

test('an answered zero with nothing on screen is a number, not a blank', () => {
  assert.equal(searchPageCount({ payload: page({ total: 0 }), printLang: 'all', shownRows: 0 }), 0);
  assert.equal(
    searchPageCount({ payload: page({ hasMore: false }), printLang: 'western', shownRows: 0 }),
    0,
    'the chip kept nothing of an exhausted window',
  );
});

test('a chip applied in the browser counts the rows it kept', () => {
  const cards = [row('product'), ...rows('western', 29), ...rows('japanese', 18)];
  const payload = page({ cards, total: 200, hasMore: true });
  assert.equal(cards.length, 48);
  // 200 is the unfiltered window the server returned; the page headlines 30.
  assert.equal(searchPageCount({ payload, printLang: 'western', shownRows: 20 }), 30);
  assert.equal(searchPageCount({ payload, printLang: 'all', shownRows: 20 }), 200);
  // Only eighteen survive the Japanese chip, below the twenty rows on screen.
  assert.equal(searchPageCount({ payload, printLang: 'japanese', shownRows: 20 }), null);
  assert.equal(searchPageCount({ payload, printLang: 'chinese', shownRows: 0 }), null);
});

test('a chip that empties a window the page walks on knows nothing yet', () => {
  const payload = page({ cards: rows('japanese', 48), total: 200, hasMore: true });
  assert.equal(searchPageCount({ payload, printLang: 'western', shownRows: 12 }), null);
  // The same window, read whole: the popup is empty, and so is the page.
  assert.equal(searchPageCount({ payload, printLang: 'western', shownRows: 0 }), null);
});

test('a page that carries no total answers nothing', () => {
  const payload = page({ cards: rows('western', 10), hasMore: true });
  assert.equal(searchPageCount({ payload, printLang: 'all', shownRows: 5 }), null);
  assert.equal(searchPageCount({ payload: page({ cards: rows('western', 10), total: 'x' }), printLang: 'all', shownRows: 5 }), null);
  // It still counts its own rows for a chip applied here.
  assert.equal(searchPageCount({ payload, printLang: 'western', shownRows: 5 }), 10);
});

test('the four chips of one window never claim a number below their own list', () => {
  const payload = page({ cards: [row('product'), ...rows('western', 11), ...rows('chinese', 6)], total: 90, hasMore: false });
  const shown = 12;
  for (const print of FOUR_PRINTS) {
    const count = searchPageCount({ payload, printLang: print, shownRows: shown });
    if (count !== null) {
      assert.ok(count >= shown, `${print}: ${count} >= ${shown}`);
    }
  }
});
