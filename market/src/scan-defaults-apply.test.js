import assert from 'node:assert/strict';
import test from 'node:test';

import { applyToAllEdits, batchDefaultRowPatch, listingLanguageForPrint, remapListingLanguage } from './scan-artwork-versions.js';

const row = (id, fields = {}) => ({ id, status: 'active', ...fields });

test('only the active rows and only the fields that differ are edited', () => {
  const rows = [
    row('a', { condition: 'NM', language: 'EN' }),
    row('b', { condition: 'EX', language: 'EN' }),
    { id: 'c', status: 'removed', condition: 'NM', language: 'EN' },
    { id: 'd', status: 'submitted', condition: 'NM', language: 'EN' },
  ];
  const { edits, undo } = applyToAllEdits(rows, { condition: 'EX', language: 'IT' });
  assert.deepEqual(edits, [
    { itemId: 'a', patch: { condition: 'EX', language: 'IT' } },
    { itemId: 'b', patch: { language: 'IT' } },
  ]);
  assert.deepEqual(undo, [
    { itemId: 'a', patch: { condition: 'NM', language: 'EN' } },
    { itemId: 'b', patch: { language: 'EN' } },
  ]);
});

test('a field the patch does not name never leaves a row alone', () => {
  const rows = [row('a', { condition: 'NM', language: 'EN', foilState: 'standard', location: 'Focobomba 006' })];
  assert.deepEqual(applyToAllEdits(rows, { condition: 'EX' }).edits, [{ itemId: 'a', patch: { condition: 'EX' } }]);
  assert.deepEqual(applyToAllEdits(rows, { language: 'IT' }).edits, [{ itemId: 'a', patch: { language: 'IT' } }]);
});

test('a row that already carries every value is skipped', () => {
  const rows = [row('a', { condition: 'EX', language: 'IT' })];
  const { edits, undo } = applyToAllEdits(rows, { condition: 'EX', language: 'IT' });
  assert.deepEqual(edits, []);
  assert.deepEqual(undo, []);
});

test('only the card fields are carried onto cards', () => {
  const rows = [row('a', { condition: 'NM' })];
  const patch = { stackSize: 4, mergeRepeats: false, quantity: 3, startPosition: 2, condition: 'EX' };
  assert.deepEqual(applyToAllEdits(rows, patch).edits, [{ itemId: 'a', patch: { condition: 'EX' } }]);
  assert.deepEqual(batchDefaultRowPatch(patch), { condition: 'EX' });
});

test('the row keeps its own language over the batch one', () => {
  assert.equal(remapListingLanguage('IT', 'EN'), 'IT');
  assert.equal(remapListingLanguage('', 'EN'), 'EN');
  assert.equal(remapListingLanguage('', ''), 'EN');
});

test('listingLanguageForPrint switches EN -> JP for japanese prints and restores western batch language on return', () => {
  assert.equal(listingLanguageForPrint('japanese', 'EN', 'EN'), 'JP');
  assert.equal(listingLanguageForPrint('japanese', 'IT', 'IT'), 'JP');
  assert.equal(listingLanguageForPrint('korean', 'EN', 'EN'), 'KO');
  assert.equal(listingLanguageForPrint('chinese', 'EN', 'EN'), 'ZH');
  assert.equal(listingLanguageForPrint('western', 'JP', 'EN'), 'EN');
  assert.equal(listingLanguageForPrint('western', 'JP', 'IT'), 'IT');
  assert.equal(listingLanguageForPrint('western', 'JP', 'JP'), 'EN');
  assert.equal(listingLanguageForPrint('western', 'FR', 'IT'), 'FR');
});
