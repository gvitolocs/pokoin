import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import test from 'node:test';
import { languageFlagSrc, publicAssetSrc, rarityAssetForName } from './filter-icons.js';

test('a blank rarity paints no icon at all', () => {
  for (const value of ['', '   ', null, undefined, 0, false]) {
    assert.equal(rarityAssetForName(value), '', `rarityAssetForName(${JSON.stringify(value)})`);
  }
});

test('a reverse finish wins over every other word in its name', () => {
  assert.equal(rarityAssetForName('Reverse'), '/rarity/reverse.svg');
  assert.equal(rarityAssetForName('Reverse Holo Foil'), '/rarity/reverse.svg');
  assert.equal(rarityAssetForName('holo reverse'), '/rarity/reverse.svg');
});

test('a promo is its own mark, not the set rarity it copies', () => {
  assert.equal(rarityAssetForName('Promo'), '/rarity/promo.svg');
  assert.equal(rarityAssetForName('Black Star Promo'), '/rarity/promo.svg');
});

test('a 1st Edition or stamped print is the stamped mark', () => {
  assert.equal(rarityAssetForName('1st Edition'), '/rarity/stamped.svg');
  assert.equal(rarityAssetForName('First Edition'), '/rarity/stamped.svg');
  assert.equal(rarityAssetForName('Stamped'), '/rarity/stamped.svg');
  // Stamped reads before the holo words it also carries.
  assert.equal(rarityAssetForName('1st Ed. Ultra Rare'), '/rarity/stamped.svg');
});

test('every foil, full-art and upscale rarity shares the holo mark', () => {
  const holo = [
    'Holo Rare', 'Foil', 'Secret Rare', 'Ultra Rare', 'Super Rare', 'Special Illustration Rare',
    'Alternate Art', 'Alt Art', 'Illustration Rare', 'Shiny Rare', 'Mythic Rare', 'Gold Secret Rare',
    'Hyper Rare', 'Rainbow Rare', 'Full Art', 'Lenticular Ghost', 'Starlight Rare', 'Quarter Century Rare',
    'QCR', 'Collector Rare', 'Prismatic Mask', 'Enchanted', 'Marvel', 'Double Rare', 'Triple Rare',
    'Ace Spec', 'Radiant', 'Amazing Rare', 'Prism', 'BREAK', 'Prime Ultra Rare', 'Legend Rare',
    'LV.X', 'Lv X', 'Pokémon ex', 'Charizard GX', 'VMAX', 'VSTAR', 'SIR', 'SAR', 'IR', 'SEC',
    'SR', 'SP', 'SSR', 'UR', 'HR', 'AR', 'CHR', 'CSR', 'Manga Rare', 'Leader', 'Legendary',
  ];
  for (const name of holo) {
    assert.equal(rarityAssetForName(name), '/rarity/holo.svg', name);
  }
});

test('a plain print is the standard mark', () => {
  for (const name of ['Common', 'Uncommon', 'Basic Energy', 'Standard', 'Normal', 'Trainer Card']) {
    assert.equal(rarityAssetForName(name), '/rarity/standard.svg', name);
  }
});

test('a name no mark describes falls to other, never silently to standard', () => {
  for (const name of ['Rare', 'V', 'Unclassified', '∞']) {
    assert.equal(rarityAssetForName(name), '/rarity/other.svg', name);
  }
});

test('the mapping ignores case and padding', () => {
  assert.equal(rarityAssetForName('  ILLUSTRATION RARE '), '/rarity/holo.svg');
  assert.equal(rarityAssetForName('reverse'), '/rarity/reverse.svg');
});

test('a printed-set rarity name reads through the same table', () => {
  // The set desk builds these from the catalog: official order keeps the words.
  assert.equal(rarityAssetForName('Rare Holo'), '/rarity/holo.svg');
  assert.equal(rarityAssetForName('Rare'), '/rarity/other.svg');
});

test('a print family maps to its combined region flag', () => {
  assert.equal(languageFlagSrc('western'), '/flags/euus.svg');
  assert.equal(languageFlagSrc('japanese'), '/flags/jpko.svg');
  assert.equal(languageFlagSrc('chinese'), '/flags/zh.svg');
  assert.equal(languageFlagSrc('korean'), '/flags/ko.svg');
  assert.equal(languageFlagSrc('indonesian'), '/flags/id.svg');
  assert.equal(languageFlagSrc('thai'), '/flags/th.svg');
  assert.equal(languageFlagSrc(' Western '), '/flags/euus.svg');
});

test('a listing language maps through the listing code table', () => {
  // The set desk offers the nationality badges, the sold graph the ISO codes.
  assert.equal(languageFlagSrc('EN'), '/flags/en.svg');
  assert.equal(languageFlagSrc('it'), '/flags/it.svg');
  assert.equal(languageFlagSrc('JP'), '/flags/jp.svg');
  assert.equal(languageFlagSrc('ja'), '/flags/jp.svg');
  assert.equal(languageFlagSrc('CN'), '/flags/zh.svg');
  assert.equal(languageFlagSrc('zht'), '/flags/zht.svg');
  assert.equal(languageFlagSrc('tw'), '/flags/zht.svg');
  assert.equal(languageFlagSrc('ko'), '/flags/ko.svg');
  assert.equal(languageFlagSrc('vi'), '/flags/vi.svg');
});

test('a blank or unmapped language paints no flag', () => {
  for (const value of ['', '  ', null, undefined, 'eastern', 'xyz', '1']) {
    assert.equal(languageFlagSrc(value), '', `languageFlagSrc(${JSON.stringify(value)})`);
  }
});

test('every flag and rarity mark the mapper returns is a real asset', () => {
  const urls = [
    ...['western', 'japanese', 'chinese', 'korean', 'indonesian', 'thai', 'EN', 'CN', 'zht'].map(languageFlagSrc),
    ...['Reverse', 'Promo', '1st Edition', 'Ultra Rare', 'Common', 'Rare'].map(rarityAssetForName),
    publicAssetSrc('games/pokemon.svg'),
    publicAssetSrc('brand/pokedex.svg'),
    publicAssetSrc('brand/flex/flex-box.svg'),
  ];
  for (const url of urls) {
    assert.ok(url, 'expected a url');
    assert.ok(existsSync(new URL(`../public${url}`, import.meta.url)), `missing asset ${url}`);
  }
});

test('a public asset path ignores its leading slash', () => {
  assert.equal(publicAssetSrc('games/pokemon.svg'), '/games/pokemon.svg');
  assert.equal(publicAssetSrc('/games/pokemon.svg'), '/games/pokemon.svg');
  assert.equal(publicAssetSrc('///brand/flex/flex-box.svg'), '/brand/flex/flex-box.svg');
});
