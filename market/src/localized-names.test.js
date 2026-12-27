import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import jpRows from './data/localized-names/jp.js';
import {
  localizedCardName,
  resetLocalizedNames,
  setLocalizedNames,
} from './localized-names-data.js';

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
  assert.equal(localizedCardName("Lillie's Comfey", 'jp'), 'リーリエのキュワワー');
  assert.equal(localizedCardName('Lillie\u2019s Clefairy ex', 'jp'), 'リーリエのピッピ ex');
  assert.equal(localizedCardName("N's Zoroark ex", 'jp'), 'Nのゾロアーク ex');
  assert.equal(localizedCardName("Hop's Snorlax", 'jp'), 'ホップのカビゴン');
  assert.equal(localizedCardName("Iono's Bellibolt ex", 'jp'), 'ナンジャモのハラバリー ex');
  assert.equal(localizedCardName("Cynthia's Garchomp ex", 'jp'), 'シロナのガブリアス ex');
  assert.equal(localizedCardName("Ethan's Ho-Oh ex", 'jp'), 'ヒビキのホウオウ ex');
  assert.equal(localizedCardName("Marnie's Grimmsnarl ex", 'jp'), 'マリィのオーロンゲ ex');
  assert.equal(localizedCardName("Steven's Metagross ex", 'jp'), 'ダイゴのメタグロス ex');
  assert.equal(localizedCardName("Misty's Psyduck", 'jp'), 'カスミのコダック');
  assert.equal(localizedCardName("_____'s Pikachu", 'jp'), '＿のピカチュウ');
  assert.equal(localizedCardName("Mega Tokyo's Pikachu", 'jp'), 'メガトウキョーのピカチュウ');
  assert.equal(localizedCardName('Unknown Trainer Card', 'jp'), '');
  assert.equal(localizedCardName('Arcanine', 'en'), '');
});

test('the desk name lookup needs no ranker, so suggest-rank stays off the card chunk', async () => {
  const source = await readFile(new URL('./localized-names-data.js', import.meta.url), 'utf8');
  assert.doesNotMatch(source, /from '\.\/suggest-rank\.js'/);
  assert.doesNotMatch(source, /import\(['"]\.\/suggest-(rank|live|catalog|pool|resolve)/);
});

test('splitting the lookup off the pool keeps the English rewrite working', async () => {
  const { englishQuery, resetLocalizedNames, setLocalizedNames } = await import('./localized-names.js');
  resetLocalizedNames();
  setLocalizedNames('fr', [['Évoli', 'Eevee'], ['Dracaufeu', 'Charizard']]);

  assert.equal(englishQuery('evoli', 'fr'), 'Eevee');
  assert.equal(englishQuery('pikachu', 'fr'), '');
  assert.equal(englishQuery('evoli', 'en'), '');
});
