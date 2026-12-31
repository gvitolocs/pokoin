import assert from 'node:assert/strict';
import test from 'node:test';
import {
  boxGroups,
  boxTitle,
  groupUnits,
  isGroupDone,
  openUnits,
  pickableLines,
  quickSort,
  splitBoxPrefix,
  undoPlan,
} from './zero-boxes.js';

const line = (key, extra = {}) => ({
  lineKey: key,
  itemId: key,
  quantity: 1,
  game: 'pokemon',
  name: `Card ${key}`,
  ...extra,
});

test('boxGroups groups by game and box, keeping first-line order', () => {
  const lines = [
    line('a', { game: 'pokemon', location: 'BOX A 008 - 5·182·18', quantity: 2 }),
    line('b', { game: 'magic', location: 'BOX M 001·1', quantity: 1 }),
    line('c', { game: 'pokemon', location: 'BOX A 008 - 5·182·19', quantity: 3 }),
    line('d', { game: 'pokemon', location: 'BOX A 001·4·2', quantity: 1 }),
  ];
  const groups = boxGroups(lines, { mode: 'box' });
  assert.deepEqual(groups.map((group) => [group.game, group.box, group.name, group.prefix, group.units]), [
    ['pokemon', 'BOX A 008 - 5', 'A 008 - 5', 'BOX', 5],
    ['magic', 'BOX M 001', 'M 001', 'BOX', 1],
    ['pokemon', 'BOX A 001', 'A 001', 'BOX', 1],
  ]);
  assert.deepEqual(groups[0].lines.map((entry) => [entry.line.lineKey, entry.place, entry.position]), [
    ['a', 1, '182·18'],
    ['c', 3, '182·19'],
  ]);
  assert.deepEqual(groups[2].lines.map((entry) => [entry.line.lineKey, entry.place, entry.position]), [
    ['d', 4, '4·2'],
  ]);
});

test('boxGroups joins lines of one box that the sort separated', () => {
  const lines = [
    line('a', { location: 'BOX A 008 - 5·1' }),
    line('b', { location: 'BOX A 001·1' }),
    line('c', { location: 'BOX A 008 - 5·2' }),
  ];
  const groups = boxGroups(lines, { mode: 'box' });
  assert.deepEqual(groups.map((group) => group.box), ['BOX A 008 - 5', 'BOX A 001']);
  assert.deepEqual(groups[0].lines.map((entry) => entry.place), [1, 3]);
});

test('boxGroups uses slot.box when present, and no location is one group per game', () => {
  const lines = [
    line('a', { game: 'pokemon', location: 'ignored·1', slot: { box: 'box2' } }),
    line('b', { game: 'pokemon', location: '' }),
    line('c', { game: 'pokemon', location: '' }),
    line('d', { game: 'magic', location: '' }),
    line('e', { game: 'magic', location: 'box2·9' }),
  ];
  const groups = boxGroups(lines, { mode: 'box' });
  assert.deepEqual(groups.map((group) => [group.game, group.box, group.lines.map((entry) => entry.line.lineKey)]), [
    ['pokemon', 'box2', ['a']],
    ['pokemon', '', ['b', 'c']],
    ['magic', '', ['d']],
    ['magic', 'box2', ['e']],
  ]);
  assert.equal(groups[0].lines[0].position, '1');
  assert.equal(groups[1].lines[0].position, '');
  assert.equal(groups[1].key === groups[2].key, false);
});

test('boxGroups flat is one group with every line and the whole location', () => {
  const lines = [
    line('a', { game: 'pokemon', location: 'BOX A 008 - 5·182·18' }),
    line('b', { game: 'magic', location: '' }),
  ];
  const groups = boxGroups(lines, { mode: 'flat' });
  assert.equal(groups.length, 1);
  assert.equal(groups[0].flat, true);
  assert.equal(groups[0].box, '');
  assert.equal(groups[0].units, 2);
  assert.deepEqual(groups[0].lines.map((entry) => [entry.line.lineKey, entry.place, entry.position]), [
    ['a', 1, 'BOX A 008 - 5·182·18'],
    ['b', 2, ''],
  ]);
  assert.deepEqual(boxGroups([], { mode: 'flat' }), []);
});

test('splitBoxPrefix needs whole common words, two different boxes, and leaves a name', () => {
  assert.deepEqual(splitBoxPrefix(['BOX A 008 - 5', 'BOX A 001']), {
    prefix: 'BOX A',
    names: ['008 - 5', '001'],
  });
  assert.deepEqual(splitBoxPrefix(['BOX A 008', 'BOXB 001']), {
    prefix: '',
    names: ['BOX A 008', 'BOXB 001'],
  });
  assert.deepEqual(splitBoxPrefix(['BOX A 008', 'BOX A 008']), {
    prefix: '',
    names: ['BOX A 008', 'BOX A 008'],
  });
  assert.deepEqual(splitBoxPrefix(['BOX A', 'BOX A 001']), {
    prefix: '',
    names: ['BOX A', 'BOX A 001'],
  });
  assert.deepEqual(splitBoxPrefix(['BOX A 008']), {
    prefix: '',
    names: ['BOX A 008'],
  });
  assert.deepEqual(splitBoxPrefix(['BOX A 008', '']), {
    prefix: '',
    names: ['BOX A 008', ''],
  });
});

test('boxGroups names one box whole and splits a shared prefix for several', () => {
  const one = boxGroups([line('a', { location: 'BOX A 008 - 5·1' })], { mode: 'box' });
  assert.equal(one[0].prefix, '');
  assert.equal(one[0].name, 'BOX A 008 - 5');

  const two = boxGroups([
    line('a', { location: 'BOX A 008 - 5·1' }),
    line('b', { location: 'BOX A 001·1' }),
  ], { mode: 'box' });
  assert.equal(two[0].prefix, 'BOX A');
  assert.equal(two[0].name, '008 - 5');
  assert.equal(two[1].prefix, 'BOX A');
  assert.equal(two[1].name, '001');
});

test('openUnits and isGroupDone follow the line done callback', () => {
  const group = boxGroups([
    line('a', { location: 'BOX A 008 - 5·1', quantity: 2 }),
    line('b', { location: 'BOX A 008 - 5·2', quantity: 3 }),
  ], { mode: 'box' })[0];
  const done = new Set(['a']);
  const isDone = (entry) => done.has(entry.lineKey);
  assert.equal(openUnits(group, isDone), 3);
  assert.equal(isGroupDone(group, isDone), false);
  done.add('b');
  assert.equal(openUnits(group, isDone), 0);
  assert.equal(isGroupDone(group, isDone), true);
  assert.equal(isGroupDone({ lines: [] }, isDone), false);
});

test('pickableLines skips done, busy and taken lines', () => {
  const lines = [line('a'), line('b'), line('c'), line('d', { ownTaken: true })];
  const picked = pickableLines(lines, {
    isDone: (entry) => entry.lineKey === 'a',
    isBusy: (entry) => entry.lineKey === 'b',
  });
  assert.deepEqual(picked.map((entry) => entry.lineKey), ['c']);
});

test('undoPlan reverses only lines still in the state the entry left them in', () => {
  const lines = [line('a'), line('b', { quantity: 2 }), line('c'), line('d', { ownTaken: true })];
  const plan = (entry, picked, busy = []) => undoPlan(entry, lines, {
    pickOf: (item) => ({ picked: picked[item.lineKey] || 0 }),
    isBusy: (item) => busy.includes(item.lineKey),
  }).map((step) => [step.line.lineKey, step.action]);
  const picks = { keys: ['a', 'b', 'gone', 'a'], direction: 'pick' };
  assert.deepEqual(plan(picks, { a: 1, b: 1 }), [['a', 'undo']], 'a half picked line stays');
  assert.deepEqual(plan(picks, { a: 1, b: 2 }), [['a', 'undo'], ['b', 'undo']]);
  assert.deepEqual(plan(picks, { a: 1, b: 2 }, ['a']), [['b', 'undo']]);
  assert.deepEqual(plan({ keys: ['a', 'c', 'd'], direction: 'undo' }, { c: 1 }), [['a', 'pick']], 'a taken box is not picked again');
});

test('boxTitle: the shared part goes above the name', () => {
  assert.deepEqual(boxTitle({ box: 'BOX A 008', name: '008', prefix: 'BOX A' }), { name: 'Box 008', short: '008', over: 'BOX A' });
  assert.deepEqual(boxTitle({ box: 'binder', name: 'binder', prefix: '' }), { name: 'binder', short: 'binder', over: '' });
  assert.equal(boxTitle({ box: '' }).short, 'No box');
  assert.equal(boxTitle({ flat: true }).name, 'All cards');
});

test('quickSort: name, price and Power Tools order, the seller order otherwise', () => {
  const lines = [
    line('a', { name: 'Zubat', lineCents: 5, powerTools: { position: 2 } }),
    line('b', { name: 'Abra', lineCents: 90, powerTools: { position: 3 } }),
    line('c', { name: 'Muk', lineCents: 20, powerTools: { position: 1 } }),
  ];
  const keys = (sort) => quickSort(lines, sort).map((entry) => entry.lineKey).join('');
  assert.deepEqual([keys('box'), keys('name'), keys('price'), keys('pt')], ['abc', 'bca', 'bca', 'cab']);
  assert.equal(groupUnits({ lines: [{ line: line('a', { quantity: 3 }) }, { line: line('b') }] }), 4);
});
