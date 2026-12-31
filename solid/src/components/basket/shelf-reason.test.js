import test from 'node:test';
import assert from 'node:assert/strict';
import { visibleRecReason, visibleShelfSubtitle } from './shelf-reason.js';

test('visibleRecReason hides a "More <card>" reason', () => {
  assert.equal(visibleRecReason('More Ivysaur'), '');
});

test('visibleRecReason hides artist credits and keeps other reasons', () => {
  assert.equal(visibleRecReason('Art by X'), '');
  assert.equal(visibleRecReason('Same artwork as a card you looked at'), 'Same artwork as a card you looked at');
});

test('visibleShelfSubtitle keeps a "More <card>" subtitle', () => {
  assert.equal(visibleShelfSubtitle('More Ivysaur'), 'More Ivysaur');
});
