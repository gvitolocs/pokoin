import assert from 'node:assert/strict';
import test from 'node:test';

import { batchValue, boxSlots, newestFirst, orderedRows, queueRows } from './scan-model.js';

function row(id, position, extra = {}) {
  return {
    id,
    position,
    status: 'active',
    quantity: 1,
    pricePkn: null,
    location: 'Box',
    defaultsSnapshot: { stack: 1, stackSize: 5, startPosition: position },
    ...extra,
  };
}

function batch(...rows) {
  return Object.fromEntries(rows.map((item) => [item.id, item]));
}

const ids = (list) => list.map((item) => item.id);

test('the card added last is shown first', () => {
  const rows = batch(row('a', 1), row('b', 2), row('c', 3));
  assert.deepEqual(ids(newestFirst(rows)), ['c', 'b', 'a']);
  const withD = { ...rows, d: row('d', 4) };
  assert.deepEqual(ids(newestFirst(withD)), ['d', 'c', 'b', 'a']);
});

test('the storage order is untouched by the display flip', () => {
  const rows = batch(row('a', 1), row('b', 2), row('c', 3));
  assert.deepEqual(ids(orderedRows(rows)), ['a', 'b', 'c']);
  assert.deepEqual(ids(queueRows(rows)), ['a', 'b', 'c']);
  assert.deepEqual(ids(newestFirst({ ...rows, d: row('d', 4) })), ['d', 'c', 'b', 'a']);
  assert.deepEqual(ids(orderedRows({ ...rows, d: row('d', 4) })), ['a', 'b', 'c', 'd']);
});

test('a copy with a fractional position sits next to its original', () => {
  const rows = batch(row('a', 1), row('a-copy', 1.5), row('b', 2));
  assert.deepEqual(ids(orderedRows(rows)), ['a', 'a-copy', 'b']);
  assert.deepEqual(ids(newestFirst(rows)), ['b', 'a-copy', 'a']);
});

test('a merged repeat leaves the queue and keeps its head in place', () => {
  const rows = batch(
    row('head', 1, { quantity: 2 }),
    row('repeat', 2, { status: 'merged', mergedInto: 'head' }),
    row('other', 3),
  );
  assert.deepEqual(ids(queueRows(rows)), ['head', 'other']);
  assert.deepEqual(ids(newestFirst(rows)), ['other', 'head']);
});

test('the display flip leaves every box slot where it was', () => {
  const rows = batch(row('a', 1), row('b', 2), row('c', 3), row('d', 4), row('e', 5));
  const occupiedAbs = new Map([['Box', 10]]);
  const slots = boxSlots(orderedRows(rows), { occupiedAbs });
  const display = newestFirst(rows);
  assert.deepEqual(ids(display), ['e', 'd', 'c', 'b', 'a']);
  // Slots are allocated from the storage order only, so the same rows read
  // newest first still hand every row the slot its position gave it.
  assert.deepEqual(boxSlots(orderedRows(rows), { occupiedAbs }), slots);
  for (const item of display) {
    assert.equal(slots.get(item.id).absStart, Number(item.position) + 10);
  }
});

test('the batch total is the value of the priced cards', () => {
  const rows = batch(row('a', 1, { pricePkn: 10 }), row('b', 2, { pricePkn: 20 }), row('c', 3, { pricePkn: 30 }));
  assert.equal(batchValue(rows).totalPkn, 60);
  const doubled = { ...rows, a: row('a', 1, { pricePkn: 10, quantity: 2 }) };
  assert.equal(batchValue(doubled).totalPkn, 70);
  const withoutB = { ...doubled };
  delete withoutB.b;
  assert.equal(batchValue(withoutB).totalPkn, 50);
  const repriced = { ...doubled, c: row('c', 3, { pricePkn: 40 }) };
  assert.equal(batchValue(repriced).totalPkn, 80);
});

test('a card without a price is unknown, not free', () => {
  const rows = batch(
    row('a', 1, { pricePkn: 10, quantity: 2 }),
    row('b', 2, { pricePkn: null, quantity: 3 }),
    row('c', 3),
  );
  const value = batchValue(rows);
  assert.equal(value.totalPkn, 20);
  assert.equal(value.pricedCards, 2);
  assert.equal(value.unpricedCards, 4);
  assert.equal(value.unpricedRows, 2);
  assert.equal(value.cards, 6);
});

test('a merged repeat is not counted twice', () => {
  const rows = batch(
    row('head', 1, { pricePkn: 15, quantity: 2 }),
    row('repeat', 2, { status: 'merged', mergedInto: 'head', pricePkn: 15, quantity: 1 }),
  );
  const value = batchValue(rows);
  assert.equal(value.totalPkn, 30);
  assert.equal(value.cards, 2);
  assert.equal(value.pricedCards, 2);
  assert.equal(value.unpricedRows, 0);
});

test('prices that do not add up in floating point add up exactly', () => {
  const rows = batch(row('a', 1, { pricePkn: 0.1 }), row('b', 2, { pricePkn: 0.2 }), row('c', 3, { pricePkn: 1.25 }));
  assert.equal(batchValue(rows).totalPkn, 1.55);
});
