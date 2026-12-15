import assert from 'node:assert/strict';
import test from 'node:test';

import {
  gridMove,
  parseScanView,
  readScanView,
  SCAN_VIEW_KEY,
  shortcutFor,
  writeScanView,
} from './scan-shortcuts.js';

/** A localStorage-shaped store that keeps what it is given. */
const store = (initial = {}) => {
  const data = { ...initial };
  return {
    data,
    getItem: (key) => (key in data ? data[key] : null),
    setItem: (key, value) => { data[key] = String(value); },
  };
};

test('left and right step one tile, up and down jump a whole row', () => {
  // 7 tiles, 3 per row: 0 1 2 / 3 4 5 / 6
  assert.equal(gridMove({ index: 1, count: 7, columns: 3, direction: 'right' }), 2);
  assert.equal(gridMove({ index: 2, count: 7, columns: 3, direction: 'left' }), 1);
  assert.equal(gridMove({ index: 1, count: 7, columns: 3, direction: 'down' }), 4);
  assert.equal(gridMove({ index: 4, count: 7, columns: 3, direction: 'up' }), 1);
  // Past the last tile of a row the step carries on at the first tile of the next.
  assert.equal(gridMove({ index: 2, count: 7, columns: 3, direction: 'right' }), 3);
  assert.equal(gridMove({ index: 3, count: 7, columns: 3, direction: 'left' }), 2);
});

test('a move over an edge keeps the focused tile', () => {
  assert.equal(gridMove({ index: 0, count: 9, columns: 3, direction: 'left' }), 0);
  assert.equal(gridMove({ index: 8, count: 9, columns: 3, direction: 'right' }), 8);
  assert.equal(gridMove({ index: 0, count: 9, columns: 3, direction: 'up' }), 0);
  assert.equal(gridMove({ index: 8, count: 9, columns: 3, direction: 'down' }), 8);
  // One row of three: both ends are edges.
  assert.equal(gridMove({ index: 2, count: 3, columns: 3, direction: 'right' }), 2);
  assert.equal(gridMove({ index: 0, count: 3, columns: 3, direction: 'down' }), 0);
});

test('down onto a short last row keeps the tile when that row has none', () => {
  // 7 tiles, 3 per row: the last row holds only index 6.
  assert.equal(gridMove({ index: 3, count: 7, columns: 3, direction: 'down' }), 6);
  assert.equal(gridMove({ index: 4, count: 7, columns: 3, direction: 'down' }), 4);
  assert.equal(gridMove({ index: 5, count: 7, columns: 3, direction: 'down' }), 5);
  assert.equal(gridMove({ index: 6, count: 7, columns: 3, direction: 'up' }), 3);
});

test('the move asks for nothing the grid cannot have', () => {
  assert.equal(gridMove({ index: 0, count: 0, columns: 3, direction: 'right' }), -1);
  assert.equal(gridMove({ index: 9, count: 4, columns: 2, direction: 'right' }), 3);
  assert.equal(gridMove({ index: -3, count: 4, columns: 2, direction: 'down' }), 2);
  assert.equal(gridMove({ index: 0, count: 4, columns: 0, direction: 'down' }), 1);
  assert.equal(gridMove(), -1);
});

test('one column moves like a list', () => {
  assert.equal(gridMove({ index: 0, count: 3, columns: 1, direction: 'down' }), 1);
  assert.equal(gridMove({ index: 2, count: 3, columns: 1, direction: 'up' }), 1);
});

test('the chosen view is read back from the store', () => {
  const memory = store();
  assert.equal(writeScanView(memory, 'grid'), true);
  assert.equal(memory.data[SCAN_VIEW_KEY], 'grid');
  assert.equal(readScanView(memory), 'grid');
  assert.equal(writeScanView(memory, 'table'), true);
  assert.equal(readScanView(memory), 'table');
});

test('a browser that remembers nothing opens on the table', () => {
  assert.equal(readScanView(store()), 'table');
  assert.equal(readScanView({}), 'table');
  assert.equal(readScanView(null), 'table');
});

test('a value the desk does not offer is the table', () => {
  assert.equal(parseScanView('cards'), 'table');
  assert.equal(parseScanView(''), 'table');
  assert.equal(parseScanView(undefined), 'table');
  assert.equal(parseScanView(null), 'table');
  assert.equal(readScanView(store({ [SCAN_VIEW_KEY]: 'TABLE ' })), 'table');
  assert.equal(readScanView(store({ [SCAN_VIEW_KEY]: 'Grid' })), 'grid');
});

test('a store that refuses is not an error, and the view stays for this session', () => {
  const blocked = {
    getItem() { throw new Error('blocked'); },
    setItem() { throw new Error('quota'); },
  };
  assert.equal(readScanView(blocked), 'table');
  assert.equal(writeScanView(blocked, 'grid'), false);
});

test('the arrow keys walk tiles in the grid and still step printings in the table', () => {
  const down = { key: 'ArrowDown', code: 'ArrowDown', target: null };
  assert.equal(shortcutFor({ ...down }, { gridView: true }).command, 'gridMove');
  assert.equal(shortcutFor({ ...down }, { gridView: true }).direction, 'down');
  assert.equal(shortcutFor({ ...down }, {}).command, 'move');
  assert.equal(shortcutFor({ ...down }, {}).delta, 1);
  const left = { key: 'ArrowLeft', code: 'ArrowLeft', target: null };
  assert.equal(shortcutFor({ ...left }, { gridView: true }).direction, 'left');
  assert.equal(shortcutFor({ ...left }, {}).command, 'candidate');
});

test('every other key keeps its table meaning in the grid', () => {
  const g = { key: 'g', code: 'KeyG', target: null };
  assert.deepEqual(shortcutFor(g, { gridView: true }), { command: 'set', field: 'language', value: 'IT', target: 'row' });
  const enter = { key: 'Enter', code: 'Enter', target: null };
  assert.equal(shortcutFor(enter, { gridView: true }).command, 'confirm');
});

test('the grid stays quiet while a pop-up or the help holds the keys', () => {
  const down = { key: 'ArrowDown', code: 'ArrowDown', target: null };
  assert.equal(shortcutFor(down, { gridView: true, modalOpen: true }), null);
  assert.equal(shortcutFor(down, { gridView: true, helpOpen: true }), null);
  assert.equal(shortcutFor({ key: 'Escape', code: 'Escape', target: null }, { gridView: true }).command, 'cancel');
});
