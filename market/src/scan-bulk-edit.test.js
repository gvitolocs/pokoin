import assert from 'node:assert/strict';
import test from 'node:test';

import { bulkEdits, UNCHANGED } from './scan-artwork-versions.js';
import { boxSlots, queueRows } from './scan-model.js';

const row = (id, fields = {}) => ({
  id,
  status: 'active',
  quantity: 1,
  condition: 'NM',
  language: 'EN',
  foilState: 'standard',
  firstEdition: false,
  signed: false,
  altered: false,
  location: 'box-a',
  ...fields,
});

const only = (fields) => ({
  condition: UNCHANGED,
  language: UNCHANGED,
  foilState: UNCHANGED,
  firstEdition: UNCHANGED,
  signed: UNCHANGED,
  altered: UNCHANGED,
  location: UNCHANGED,
  pricing: UNCHANGED,
  ...fields,
});

const picked = (...ids) => new Set(ids);

test('the picked rows take only the fields set and only where they differ', () => {
  const rows = [
    row('r1', { condition: 'NM', language: 'EN', foilState: 'holo' }),
    row('r2', { condition: 'SP', language: 'FR' }),
    row('r3', { condition: 'Poor', language: 'JP', signed: true }),
    row('r4', { condition: 'NM', language: 'EN', quantity: 3 }),
    row('r5', { condition: 'PL', language: 'DE', foilState: 'reverse' }),
    row('r6', { condition: 'MP', language: 'EN' }),
    row('r7', { condition: 'SP', language: 'ES', altered: true }),
    row('r8', { condition: 'NM', language: 'IT' }),
    row('r9', { condition: 'MP', language: 'PL' }),
    row('r10', { condition: 'Poor', language: 'EN', firstEdition: true, quantity: 2 }),
  ];
  const { edits, undo, changedRows } = bulkEdits(rows, picked('r2', 'r5', 'r8', 'r10'), only({ condition: 'MP', language: 'IT' }));
  assert.deepEqual(edits, [
    { itemId: 'r2', patch: { condition: 'MP', language: 'IT' } },
    { itemId: 'r5', patch: { condition: 'MP', language: 'IT' } },
    // r8 is already IT: the write names its condition and leaves the language alone.
    { itemId: 'r8', patch: { condition: 'MP' } },
    { itemId: 'r10', patch: { condition: 'MP', language: 'IT' } },
  ]);
  assert.deepEqual(undo, [
    { itemId: 'r2', patch: { condition: 'SP', language: 'FR' } },
    { itemId: 'r5', patch: { condition: 'PL', language: 'DE' } },
    { itemId: 'r8', patch: { condition: 'NM' } },
    { itemId: 'r10', patch: { condition: 'Poor', language: 'EN' } },
  ]);
  // r3, r6 and r9 differ from the target as well, and are named nowhere: not picked.
  assert.deepEqual(changedRows.map((each) => each.id), ['r2', 'r5', 'r8', 'r10']);
  // "Apply to N cards" counts cards, and a row of a stack is more than one card.
  assert.equal(changedRows.reduce((sum, each) => sum + Number(each.quantity), 0), 5);
});

test('nothing is written for a picked row that already holds every value', () => {
  const rows = [row('a', { condition: 'MP', language: 'IT' }), row('b', { condition: 'NM', language: 'EN' })];
  const { edits, undo, changedRows } = bulkEdits(rows, picked('a', 'b'), only({ condition: 'MP' }));
  assert.deepEqual(edits, [{ itemId: 'b', patch: { condition: 'MP' } }]);
  assert.deepEqual(undo, [{ itemId: 'b', patch: { condition: 'NM' } }]);
  assert.deepEqual(changedRows.map((each) => each.id), ['b']);
});

test('a flag left Unchanged passes over mixed flags, On and Off set only the rows that differ', () => {
  const rows = [
    row('a', { firstEdition: true, signed: false, altered: false }),
    row('b', { firstEdition: false, signed: true, altered: true }),
    row('c', { firstEdition: true, signed: true, altered: false }),
  ];
  assert.deepEqual(bulkEdits(rows, picked('a', 'b', 'c'), only({})).edits, []);
  assert.deepEqual(bulkEdits(rows, picked('a', 'b', 'c'), only({ firstEdition: UNCHANGED, signed: UNCHANGED, altered: UNCHANGED })).edits, []);

  const on = bulkEdits(rows, picked('a', 'b', 'c'), only({ firstEdition: true }));
  assert.deepEqual(on.edits, [{ itemId: 'b', patch: { firstEdition: true } }]);
  assert.deepEqual(on.undo, [{ itemId: 'b', patch: { firstEdition: false } }]);

  const off = bulkEdits(rows, picked('a', 'b', 'c'), only({ firstEdition: false }));
  assert.deepEqual(off.edits, [
    { itemId: 'a', patch: { firstEdition: false } },
    { itemId: 'c', patch: { firstEdition: false } },
  ]);

  const two = bulkEdits(rows, picked('a', 'b', 'c'), only({ signed: false, altered: true }));
  assert.deepEqual(two.edits, [
    // a holds signed already: only its altered flag moves.
    { itemId: 'a', patch: { altered: true } },
    { itemId: 'b', patch: { signed: false } },
    { itemId: 'c', patch: { signed: false, altered: true } },
  ]);
  assert.deepEqual(two.undo, [
    { itemId: 'a', patch: { altered: false } },
    { itemId: 'b', patch: { signed: true } },
    { itemId: 'c', patch: { signed: true, altered: false } },
  ]);
});

test('a pricing choice becomes the row’s own and goes back to what it was', () => {
  const rows = [
    row('follows'),
    row('grouped', { pricing: { groupId: 'g1' } }),
    row('other', { pricing: { strategyId: 's9' } }),
    row('unpriced', { pricing: { none: true } }),
  ];
  const { edits, undo } = bulkEdits(
    rows,
    picked('follows', 'grouped', 'other', 'unpriced'),
    only({ pricing: { groupId: 'g1' } }),
  );
  assert.deepEqual(edits, [
    { itemId: 'follows', patch: { pricing: { groupId: 'g1' } } },
    { itemId: 'other', patch: { pricing: { groupId: 'g1' } } },
    { itemId: 'unpriced', patch: { pricing: { groupId: 'g1' } } },
  ]);
  assert.deepEqual(undo, [
    // The row that followed the batch goes back to following it.
    { itemId: 'follows', patch: { pricing: null } },
    { itemId: 'other', patch: { pricing: { strategyId: 's9' } } },
    { itemId: 'unpriced', patch: { pricing: { none: true } } },
  ]);
});

test('a picked row that stopped being active is left out', () => {
  const rows = [
    row('live'),
    row('merged', { status: 'merged' }),
    row('removed', { status: 'removed' }),
    row('listed', { status: 'submitted' }),
  ];
  const { edits, undo } = bulkEdits(rows, picked('live', 'merged', 'removed', 'listed'), only({ condition: 'MP', location: 'box-z' }));
  assert.deepEqual(edits, [{ itemId: 'live', patch: { condition: 'MP', location: 'box-z' } }]);
  assert.deepEqual(undo, [{ itemId: 'live', patch: { condition: 'NM', location: 'box-a' } }]);
});

test('one box for several rows still leaves every card its own slot', () => {
  // The capture-time snapshot is what places a card; the box string only names it.
  const snap = { stack: 1, stackSize: 5, startPosition: 1 };
  const rows = {
    a: row('a', { position: 1, location: 'box-a', defaultsSnapshot: snap }),
    b: row('b', { position: 2, location: 'box-b·1·4', defaultsSnapshot: snap }),
    c: row('c', { position: 3, location: 'box-c', defaultsSnapshot: snap }),
    d: row('d', { position: 4, location: 'box-d', defaultsSnapshot: snap }),
  };
  const { edits } = bulkEdits(Object.values(rows), picked('a', 'b', 'c'), only({ location: 'box-e' }));
  assert.deepEqual(edits.map((edit) => edit.patch.location), ['box-e', 'box-e', 'box-e']);

  const applied = { ...rows };
  for (const edit of edits) applied[edit.itemId] = { ...applied[edit.itemId], ...edit.patch };
  const slots = boxSlots(queueRows(applied));
  assert.deepEqual(['a', 'b', 'c'].map((id) => slots.get(id).start), [1, 2, 3]);
  assert.equal(new Set(['a', 'b', 'c'].map((id) => slots.get(id).absStart)).size, 3);
  // d was never picked, so it keeps the box it had.
  assert.equal(queueRows(applied).find((each) => each.id === 'd').location, 'box-d');
  assert.equal(slots.get('d').absStart, 1);
});
