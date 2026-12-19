import test from 'node:test';
import assert from 'node:assert/strict';
import jpRows from './data/localized-names/jp.js';
import {
  localizedCardName,
  resetLocalizedNames,
  setLocalizedNames,
} from './localized-names.js';

test('localizedCardName resolves exact Japanese Pokemon names and clean prefixes/suffixes', () => {
  resetLocalizedNames();
  setLocalizedNames('jp', jpRows);

  assert.equal(localizedCardName('Arcanine', 'jp'), 'ウインディ');
  assert.equal(localizedCardName('Arcanine ex', 'jp'), 'ウインディ ex');
  assert.equal(localizedCardName('Dark Arcanine', 'jp'), 'わるいウインディ');
  assert.equal(localizedCardName('Hisuian Arcanine V', 'jp'), 'ヒスイウインディ V');
  assert.equal(localizedCardName('Shining Charizard', 'jp'), 'ひかるリザードン');
  assert.equal(localizedCardName('Shining Mewtwo', 'jp'), 'ひかるミュウツー');
  assert.equal(localizedCardName("Rocket's Mewtwo", 'jp'), 'ロケット団のミュウツー');
  assert.equal(localizedCardName('Unknown Trainer Card', 'jp'), '');
  assert.equal(localizedCardName('Arcanine', 'en'), '');
});
