import assert from 'node:assert/strict';
import test from 'node:test';

import {
  activeTabKey,
  createTabGeneration,
  nextTabLabel,
  pickRestoredTab,
  readActiveTabId,
  tabCardCount,
  writeActiveTabId,
} from './tabs.js';

/** The slice of Web Storage the desk uses; a throwing one stands for private mode. */
function fakeStore(initial = {}, { throws = false } = {}) {
  const data = { ...initial };
  return {
    data,
    getItem(key) {
      if (throws) throw new Error('blocked');
      return Object.hasOwn(data, key) ? data[key] : null;
    },
    setItem(key, value) {
      if (throws) throw new Error('blocked');
      data[key] = String(value);
    },
    removeItem(key) {
      if (throws) throw new Error('blocked');
      delete data[key];
    },
  };
}

const tab = (id, title, cardCount) => ({ id, title, cardCount });

test('the active tab is remembered per seller, not per browser', () => {
  const store = fakeStore();
  assert.equal(activeTabKey('u1'), 'pokoin.scan.active-tab:u1');
  assert.notEqual(activeTabKey('u1'), activeTabKey('u2'));

  writeActiveTabId(store, 'u1', 'b1');
  writeActiveTabId(store, 'u2', 'b2');
  assert.equal(readActiveTabId(store, 'u1'), 'b1');
  assert.equal(readActiveTabId(store, 'u2'), 'b2');

  // Closing the last tab clears the key: nothing is restored onto a dead batch.
  writeActiveTabId(store, 'u1', '');
  assert.equal(readActiveTabId(store, 'u1'), '');
});

test('a blocked store leaves the desk working without a restored tab', () => {
  const store = fakeStore({ 'pokoin.scan.active-tab:u1': 'b1' }, { throws: true });
  assert.equal(readActiveTabId(store, 'u1'), '');
  assert.doesNotThrow(() => writeActiveTabId(store, 'u1', 'b2'));
  // A store that is not there at all is the same as an empty one.
  assert.equal(readActiveTabId(undefined, 'u1'), '');
  assert.doesNotThrow(() => writeActiveTabId(undefined, 'u1', 'b2'));
});

test('a reload lands on the saved tab only while it is still open', () => {
  const tabs = [tab('b1', 'Tab 1', 3), tab('b2', 'Tab 2', 0)];
  assert.equal(pickRestoredTab(tabs, 'b2'), 'b2');
  // Submitted, discarded or never created: the desk starts on the server's pick.
  assert.equal(pickRestoredTab(tabs, 'b9'), '');
  assert.equal(pickRestoredTab(tabs, ''), '');
  assert.equal(pickRestoredTab([], 'b1'), '');
  assert.equal(pickRestoredTab(null, 'b1'), '');
  // Junk in the list is skipped, not trusted.
  assert.equal(pickRestoredTab([null, { title: 'Tab 1' }, tab('b1', 'Tab 1', 1)], 'b1'), 'b1');
});

test('the next tab takes a number nothing else holds', () => {
  assert.equal(nextTabLabel([]), 'Tab 1');
  assert.equal(nextTabLabel([tab('b1', 'Tab 1', 0), tab('b2', 'Tab 2', 0)]), 'Tab 3');
  // Renamed away from the numbering: the count is the floor, so no second "Tab 1".
  assert.equal(nextTabLabel([tab('b1', 'Box A', 0), tab('b2', 'Box B', 0)]), 'Tab 3');
  assert.equal(nextTabLabel([tab('b1', 'Tab 7', 0)]), 'Tab 8');
  assert.equal(nextTabLabel([tab('b1', '  Tab 2  ', 0)]), 'Tab 3');
  assert.equal(nextTabLabel([null, undefined]), 'Tab 3');
  assert.equal(nextTabLabel(null), 'Tab 1');
});

test('the badge counts the queue on screen and the server count elsewhere', () => {
  assert.equal(tabCardCount(tab('b1', 'Tab 1', 4), { current: true, cards: 9 }), 9);
  assert.equal(tabCardCount(tab('b1', 'Tab 1', 4), { current: false, cards: 9 }), 4);
  // The tab being worked on never shows a stale server count.
  assert.equal(tabCardCount(tab('b1', 'Tab 1', 4), { current: true, cards: 0 }), 0);
  assert.equal(tabCardCount(tab('b1', 'Tab 1', 'junk'), {}), 0);
  assert.equal(tabCardCount(null, {}), 0);
});

test('the generation guard retires the tab an answer was asked for', () => {
  const gen = createTabGeneration();
  assert.equal(gen.current, 0);
  const first = gen.next();
  assert.equal(first, 1);
  assert.ok(gen.isCurrent(first));
  assert.equal(gen.next(), 2);
  // Tab 1's answer arrives after the seller moved to Tab 2: it is dropped.
  assert.ok(!gen.isCurrent(first));
  assert.ok(gen.isCurrent(2));
  // The number only ever goes up, so a captured one can never come back.
  const seen = [gen.next(), gen.next(), gen.next()];
  assert.deepEqual(seen, [3, 4, 5]);
  assert.ok(!gen.isCurrent(1) && !gen.isCurrent(4));
  assert.ok(gen.isCurrent(5));
});

test('an answer from a tab left behind cannot paint the tab switched to', () => {
  const gen = createTabGeneration();
  const painted = { rows: {} };

  // Tab 1 starts a snapshot read, the seller switches, Tab 1's read answers late.
  const asked = gen.next();
  const tabOneRows = { 'r1': { cardName: 'Tab 1 card' } };
  gen.next();
  const tabTwoRows = { 'r2': { cardName: 'Tab 2 card' } };

  if (gen.isCurrent(asked)) painted.rows = tabOneRows;
  if (gen.isCurrent(2)) painted.rows = tabTwoRows;
  assert.deepEqual(Object.keys(painted.rows), ['r2']);

  // The same guard on a stream frame: the old tab's frames are inert.
  const streamGen = 1;
  const frames = [];
  const onFrame = (id) => {
    if (!gen.isCurrent(streamGen)) return;
    frames.push(id);
  };
  onFrame('f1');
  assert.deepEqual(frames, []);
});