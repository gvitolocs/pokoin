import test from 'node:test';
import assert from 'node:assert/strict';
import { clipSuggestCollector } from './identity.js';

test('the search list shows a whole card number, so printings of one card can be told apart', () => {
  const printings = ['OS02/R02-052', 'OS02/R02-052OFR', 'OS02/R02-052SP', 'GA19/S131-101SSP'];
  assert.deepEqual(printings.map(clipSuggestCollector), printings);
  assert.equal(clipSuggestCollector(' 025/165 '), '025/165');
  assert.equal(clipSuggestCollector('X'.repeat(30)), `${'X'.repeat(20)}…`);
  assert.equal(clipSuggestCollector(null), '');
});
