import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  CODE_KEY,
  CODE_KEEP_MS,
  accessChoices,
  askedDays,
  askerName,
  dayChoices,
  dropCode,
  grantNote,
  keepCode,
  lowerAccess,
  takeCode,
} from './tool-connect.js';

const CODE = 'Zk3mQ7tW1yE4pA9sD2fH6j';

function store(initial = {}) {
  const map = new Map(Object.entries(initial));
  return { map, keys: () => [...map.keys()], getItem: (k) => (map.has(k) ? map.get(k) : null), setItem: (k, v) => map.set(k, String(v)), removeItem: (k) => map.delete(k) };
}

test('a kept code is read once and then gone', () => {
  const bag = store();
  assert.equal(keepCode(bag, CODE), true);
  assert.deepEqual(bag.keys(), [CODE_KEY]);
  assert.equal(takeCode(bag), CODE);
  assert.equal(takeCode(bag), '');
});

test('a code kept for more than five minutes is not a code', () => {
  const bag = store();
  keepCode(bag, CODE, 1000);
  assert.equal(takeCode(bag, 1000 + CODE_KEEP_MS), CODE);
  assert.equal(takeCode(bag, 1000 + CODE_KEEP_MS + 1), '');
  // Nothing is left behind either way.
  assert.equal(bag.getItem(CODE_KEY), null);
});

test('a kept record that is not a code is read as none', () => {
  for (const raw of ['', 'not json', 'null', '{}', JSON.stringify({ code: 'short' }), JSON.stringify({ code: '../x' }), JSON.stringify({ code: CODE })]) {
    assert.equal(takeCode(store({ [CODE_KEY]: raw }), 10), '', raw);
  }
});

test('an answered ask leaves no code behind', () => {
  const bag = store();
  keepCode(bag, CODE);
  dropCode(bag);
  assert.deepEqual(bag.keys(), []);
  dropCode(store({ [CODE_KEY]: CODE }));
  dropCode(null);
  dropCode({ removeItem: () => { throw new Error('private mode'); } });
});

test('a store that cannot be written is no problem', () => {
  const broken = { getItem: () => { throw new Error('private mode'); }, setItem: () => { throw new Error('private mode'); }, removeItem: () => {} };
  assert.equal(keepCode(broken, CODE), false);
  assert.equal(takeCode(broken), '');
  assert.equal(keepCode(null, CODE), false);
});

test('an ask for selling offers both, an ask for reading offers one', () => {
  assert.deepEqual(accessChoices('sell'), ['read', 'sell']);
  for (const asked of ['read', '', undefined, 'sell ', 'write']) assert.deepEqual(accessChoices(asked), ['read'], String(asked));
});

test('a person may lower what a tool may do, never raise it', () => {
  assert.equal(lowerAccess('sell', 'read'), 'read');
  assert.equal(lowerAccess('sell', 'sell'), 'sell');
  assert.equal(lowerAccess('read', 'sell'), 'read');
  assert.equal(lowerAccess('read', 'read'), 'read');
  assert.equal(lowerAccess('', 'sell'), 'read');
});

test('the lengths offered never pass what was asked', () => {
  assert.deepEqual(dayChoices(180), [30, 90, 180]);
  assert.deepEqual(dayChoices(120), [30, 90]);
  assert.deepEqual(dayChoices(30), [30]);
  assert.deepEqual(dayChoices(7), [7]);
  assert.deepEqual(dayChoices(0), [30, 90]);
  assert.equal(askedDays(180), 180);
  assert.equal(askedDays(120), 90);
  assert.equal(askedDays(7), 7);
});

test('the ask is named by the tool and its machine', () => {
  assert.equal(askerName({ client: 'pokoin-cli', label: 'macOS' }), 'Pokoin CLI on macOS');
  assert.equal(askerName({ client: 'pokoin-cli' }), 'Pokoin CLI');
  assert.equal(askerName({ client: 'pokoin-cli', label: 'Pokoin CLI on Linux' }), 'Pokoin CLI on Linux');
  assert.equal(askerName({ label: 'My scanner' }), 'My scanner');
  assert.equal(askerName({}), 'A tool');
});

test('a tool token says what it may do and until when', () => {
  assert.equal(grantNote({}), null);
  assert.equal(grantNote({ label: 'Card Rails' }), null);
  assert.equal(grantNote({ access: 'read', expiresAt: '2027-04-02T00:00:00Z' }).access, 'looks only');
  assert.equal(grantNote({ access: 'sell', expiresAt: '2027-04-02T00:00:00Z' }).access, 'can sell');
  assert.equal(grantNote({ access: 'sell', expiresAt: 'not a date' }).until, '');
  assert.match(grantNote({ access: 'sell', expiresAt: '2027-04-02T00:00:00Z' }).until, /Apr/i);
});
