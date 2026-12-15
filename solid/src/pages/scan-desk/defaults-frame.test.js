import assert from 'node:assert/strict';
import test from 'node:test';

import { applyBatchFrame } from './defaults-write.js';

const batch = () => ({
  id: 'batch-1',
  status: 'open',
  cards: 3,
  rows: 3,
  defaults: { language: 'IT', condition: 'MP' },
  defaultsVersion: 4,
});

test('a frame with an older version keeps the defaults already on the desk', () => {
  const next = applyBatchFrame(batch(), {
    id: 'batch-1',
    status: 'open',
    cards: 5,
    rows: 5,
    defaults: { language: 'EN', condition: 'NM' },
    defaultsVersion: 2,
  });
  assert.deepEqual(next.defaults, { language: 'IT', condition: 'MP' });
  assert.equal(next.defaultsVersion, 4);
  assert.equal(next.cards, 5, 'the frame still moves the counters it knows');
  assert.equal(next.rows, 5);
});

test('a frame with the same version takes the defaults it carries', () => {
  const next = applyBatchFrame(batch(), { ...batch(), defaults: { language: 'EN', condition: 'NM' } });
  assert.deepEqual(next.defaults, { language: 'EN', condition: 'NM' });
  assert.equal(next.defaultsVersion, 4);
});

test('a frame with a newer version takes its defaults and its version', () => {
  const next = applyBatchFrame(batch(), {
    ...batch(),
    status: 'submitted',
    defaults: { language: 'EN', condition: 'NM' },
    defaultsVersion: 5,
  });
  assert.deepEqual(next.defaults, { language: 'EN', condition: 'NM' });
  assert.equal(next.defaultsVersion, 5);
  assert.equal(next.status, 'submitted');
});

test('a frame that does not say a version is merged as it is', () => {
  const next = applyBatchFrame(batch(), { status: 'submitted', cards: 9 });
  assert.equal(next.status, 'submitted');
  assert.equal(next.cards, 9);
  assert.deepEqual(next.defaults, { language: 'IT', condition: 'MP' });
  assert.equal(next.defaultsVersion, 4);
});

test('a frame that is not there leaves the batch alone', () => {
  const prev = batch();
  assert.equal(applyBatchFrame(prev, null), prev);
  assert.equal(applyBatchFrame(prev, undefined), prev);
});
