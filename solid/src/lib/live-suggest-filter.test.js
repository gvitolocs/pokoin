import assert from 'node:assert/strict';
import test from 'node:test';
import { filterSatelliteRows, satelliteQueryTokens } from './live-suggest-filter.js';

test('satelliteQueryTokens normalizes punctuation and deduplicates', () => {
  assert.deepEqual(satelliteQueryTokens('039 vet'), ['039', 'vet']);
  assert.deepEqual(satelliteQueryTokens('OP-01 Luffy op-01'), ['op01', 'luffy']);
});

test('satelliteQueryTokens keeps a collector number slash inside its token', () => {
  assert.deepEqual(satelliteQueryTokens('199/165 199'), ['199/165', '199']);
});

test('filterSatelliteRows instantly narrows cached rows by number and name prefix', () => {
  const rows = [
    { id: '1', name: 'Veteran Swordsmith', set: 'Magic 2010', number: '039' },
    { id: '2', name: 'Vanguard Shield', set: 'Magic 2010', number: '039' },
    { id: '3', name: 'Veteran Explorer', set: 'Weatherlight', number: '140' },
  ];
  assert.deepEqual(
    filterSatelliteRows(rows, '039 vet').map((r) => r.id),
    ['1'],
  );
  assert.deepEqual(
    filterSatelliteRows(rows, '039 v').map((r) => r.id),
    ['1', '2'],
  );
  assert.deepEqual(filterSatelliteRows(rows, '039 zzz'), []);
});

test('filterSatelliteRows matches a printed n/m number by either half', () => {
  const rows = [
    { id: 'slash', name: 'Sol Ring', set: 'Aera', number: '199/165' },
    { id: 'other', name: 'Swamp', set: 'Aera', number: '250/165' },
  ];
  assert.deepEqual(filterSatelliteRows(rows, '199/165').map((r) => r.id), ['slash']);
  assert.deepEqual(filterSatelliteRows(rows, '199').map((r) => r.id), ['slash']);
  assert.deepEqual(filterSatelliteRows(rows, '165').map((r) => r.id), ['slash', 'other']);
});

test('filterSatelliteRows ignores leading zeros in collector numbers', () => {
  const rows = [
    { id: 'padded', name: 'Isamaru, Hound of Konda', set: 'Champions', number: '039' },
    { id: 'bare', name: 'Iwamori of the Open Fist', set: 'Champions', number: '39' },
    { id: 'pair', name: 'Kaori, Blazing Scout', set: 'Champions', number: '037/165' },
  ];
  assert.deepEqual(filterSatelliteRows(rows, '39').map((r) => r.id), ['padded', 'bare']);
  assert.deepEqual(filterSatelliteRows(rows, '039').map((r) => r.id), ['padded', 'bare']);
  assert.deepEqual(filterSatelliteRows(rows, '37/165').map((r) => r.id), ['pair']);
});

test('filterSatelliteRows folds diacritics so Legion and Légion narrow alike', () => {
  const rows = [
    { id: 'accented', name: 'Légion Origine', set: 'Aera', number: '12' },
    { id: 'plain', name: 'Legion Hound', set: 'Weatherlight', number: '039' },
    { id: 'set', name: 'Herald of Aera', set: 'Légion Aera', number: '7' },
  ];
  const withAccent = filterSatelliteRows(rows, 'Légion').map((r) => r.id);
  assert.deepEqual(withAccent, ['accented', 'plain', 'set']);
  assert.deepEqual(filterSatelliteRows(rows, 'legion').map((r) => r.id), withAccent);
  assert.deepEqual(filterSatelliteRows(rows, 'legio').map((r) => r.id), withAccent);
});

test('filterSatelliteRows never matches a token that straddles two fields', () => {
  const rows = [{ id: 'a', name: 'Legion', set: 'Aera', number: '39' }];
  assert.deepEqual(filterSatelliteRows(rows, 'legionaera'), []);
  assert.deepEqual(filterSatelliteRows(rows, 'aera39'), []);
  // The same words as separate tokens still narrow to the row.
  assert.deepEqual(filterSatelliteRows(rows, 'legion aera').map((r) => r.id), ['a']);
});

test('filterSatelliteRows drops rows without a matching token and empty queries', () => {
  const rows = [{ id: 'a', name: 'Légion', set: 'Aera', number: '39' }];
  assert.deepEqual(filterSatelliteRows(rows, ''), []);
  assert.deepEqual(filterSatelliteRows(rows, '   '), []);
  assert.deepEqual(filterSatelliteRows([], 'legion'), []);
  assert.deepEqual(filterSatelliteRows([{ id: 'x', name: '', set: '', number: '' }], 'legion'), []);
});
