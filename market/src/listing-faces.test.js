import test from 'node:test';
import assert from 'node:assert/strict';
import { listingFoilOptions } from './listing-faces.js';
import { listingExtraTags } from './listing-meta.js';
import {
  batchCounts,
  cycleFinish,
  normalizeScanFinish,
  scanFinishOptions,
} from './scan-model.js';

test('listing faces: Pokémon keeps Reverse, Magic uses Foil / Non-foil', () => {
  assert.deepEqual(listingFoilOptions('pokemon').map((row) => row.value), [
    'standard', 'holo', 'reverse', 'stamped', 'promo', 'other',
  ]);
  assert.deepEqual(listingFoilOptions('magic').map((row) => row.label), ['Non-foil', 'Foil']);
  assert.deepEqual(scanFinishOptions('magic').map((row) => row.value), ['standard', 'foil']);
  assert.equal(normalizeScanFinish('reverse', 'magic'), 'foil');
  assert.equal(normalizeScanFinish('reverse', 'pokemon'), 'reverse');
  assert.equal(cycleFinish('standard', 1, scanFinishOptions('magic')), 'foil');
});

test('VAULT and shop tags say Foil on Magic and Reverse on Pokémon', () => {
  assert.deepEqual(listingExtraTags({ reverse: true, foilState: 'reverse', marketplaceGame: 'pokemon' }), ['Reverse']);
  assert.deepEqual(listingExtraTags({ reverse: true, foilState: 'reverse', marketplaceGame: 'magic' }), ['Foil']);
  assert.deepEqual(listingExtraTags({ foilState: 'foil', marketplaceGame: 'magic' }), ['Foil']);
  assert.deepEqual(listingExtraTags({ foilState: 'holo', marketplaceGame: 'pokemon' }), ['Holo']);
});

test('scan desk counts displayed submitted rows so the header is not 0 while a row is on screen', () => {
  const rows = {
    a: { id: 'a', status: 'submitted', quantity: 1, cardId: '1', recognitionState: 'matched' },
  };
  assert.equal(batchCounts(rows).rows, 0);
  assert.equal(batchCounts(rows, { displayed: true }).rows, 1);
  assert.equal(batchCounts(rows, { displayed: true }).cards, 1);
});
