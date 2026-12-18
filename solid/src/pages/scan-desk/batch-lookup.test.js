import test from 'node:test';
import assert from 'node:assert/strict';
import { matchesBatchLookup } from './batch-lookup.js';

const sample = {
  name: 'Marowak',
  setName: 'Aquapolis',
  collectorNumber: '54/147',
  language: 'EN',
  condition: 'NM',
  finish: 'Standard',
  location: 'megaevoluzionietb',
};

test('matchesBatchLookup: empty query matches everything', () => {
  assert.equal(matchesBatchLookup(sample, ''), true);
  assert.equal(matchesBatchLookup(sample, '   '), true);
});

test('matchesBatchLookup: matches single and multi-token queries across fields', () => {
  assert.equal(matchesBatchLookup(sample, 'maro'), true);
  assert.equal(matchesBatchLookup(sample, 'aquapolis 54'), true);
  assert.equal(matchesBatchLookup(sample, 'marowak en nm'), true);
  assert.equal(matchesBatchLookup(sample, 'megaevol'), true);
  assert.equal(matchesBatchLookup(sample, '41-43', { slotLabel: '41-43' }), true);
  assert.equal(matchesBatchLookup(sample, 'testcm', { pricingLabel: 'testcm' }), true);
  assert.equal(matchesBatchLookup(sample, 'marowak jp'), false);
  assert.equal(matchesBatchLookup(sample, 'charizard'), false);
});
