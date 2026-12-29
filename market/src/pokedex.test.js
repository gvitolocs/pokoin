import test from 'node:test';
import assert from 'node:assert/strict';
import {
  TRAINER_DEX,
  pokedexNumber,
  pokedexSortValue,
  pokedexTokens,
} from './pokedex.js';

test('glued Mega prefixes resolve to the species National Dex number', () => {
  assert.equal(pokedexNumber('MScizor ex'), 212);
  assert.equal(pokedexNumber('MAerodactyl EX'), 142);
  assert.equal(pokedexNumber('MBeedrill EX'), 15);
  assert.equal(pokedexNumber('MBlaziken EX'), 257);
  assert.equal(pokedexNumber('MGardevoir EX'), 282);
  assert.equal(pokedexNumber('MManectric ex'), 310);
  assert.equal(pokedexNumber('MRayquaza ex'), 384);
  assert.equal(pokedexNumber('MSalamence ex'), 373);
  assert.equal(pokedexNumber('MSceptile ex'), 254);
  assert.equal(pokedexNumber('MSharpedo ex'), 319);
  assert.equal(pokedexNumber('MSlowbro ex'), 80);
  assert.deepEqual(pokedexTokens('MScizor ex'), ['m', 'scizor', 'ex']);
});

test('glued uppercase mechanic suffixes resolve to the species National Dex number', () => {
  assert.equal(pokedexNumber('Alolan NinetalesGX'), 38);
  assert.equal(pokedexNumber('Ho-OhEX'), 250);
  assert.equal(pokedexNumber('KangaskhanEX'), 115);
  assert.equal(pokedexNumber('Kommo-oGX'), 784);
  assert.equal(pokedexNumber('Tapu KokoGX'), 785);
});

test('known catalogue typo resolves without leaking trainers into Dex order', () => {
  assert.equal(pokedexNumber('Oriocorio GX'), 741);
  assert.equal(pokedexSortValue({ name: 'Scizor Spirit Link' }), TRAINER_DEX);
  assert.equal(pokedexSortValue({ name: 'Splash Energy' }), TRAINER_DEX);
  assert.equal(pokedexSortValue({ name: 'MSachiko ex' }), TRAINER_DEX);
  assert.equal(pokedexSortValue({ name: 'Master Ball' }), TRAINER_DEX);
});
