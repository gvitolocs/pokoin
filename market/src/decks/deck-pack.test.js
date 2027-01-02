import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { isC1 } from '../compact.js';
import { buildDeckIndex } from './deck-index.js';
import { imagePath, nameKey, printingIdsOf, unpackDeckCards } from './deck-pack.js';

// Written by the packer: pokoin-rust/apps/api/src/jobs/deck_card_facts/tests.rs holds it to this file.
const sample = JSON.parse(readFileSync(new URL('./deck-pack.sample.json', import.meta.url), 'utf8'));

test('reads what the packer writes', () => {
  assert.ok(isC1(sample));
  const list = unpackDeckCards(sample);
  assert.equal(list.game, 'one_piece');
  assert.match(list.version, /^[0-9a-f]{16}$/);
  assert.equal(list.count, 14);

  const [luffy, nami] = list.cards;
  assert.deepEqual(
    [luffy.key, luffy.name, luffy.kind, luffy.cost, luffy.colors, luffy.stats],
    ['monkeydluffy', 'Monkey.D.Luffy', 'leader', null, [], { power: 5000 }],
  );
  assert.deepEqual(luffy.printings, [['12', 'ST01-001', 'Starter', 'https://elsewhere.test/a.png']]);

  assert.deepEqual([nami.key, nami.cost, nami.colors, nami.stats], ['OP01-016', 1, ['Red'], {}]);
  assert.deepEqual([nami.cardId, nami.number, nami.set], ['20', 'OP01-016', 'Romance Dawn']);
  assert.equal(nami.image, 'one-piece/10_nami-foil_homepage.webp');
  assert.deepEqual(nami.printings, [
    ['20', 'OP01-016', 'Romance Dawn', 'one-piece/10_nami-foil_homepage.webp'],
    ['10', 'OP01-016', 'Romance Dawn', 'one-piece/5_nami_homepage.webp'],
    ['30', '', 'Promos', 'one-piece/15_cat-burglar_homepage.webp'],
  ]);

  const last = list.cards.at(-1);
  assert.deepEqual([last.key, last.cardId, last.image], ['crew12', '124', 'one-piece/62_crew-12_homepage.webp']);
});

test('a card works behind a proxy and in the index', () => {
  const list = unpackDeckCards(sample);
  const wrapped = new Proxy(list.cards[1], {});
  assert.equal(wrapped.printings.length, 3);
  assert.equal(wrapped.image, list.cards[1].image);

  const index = buildDeckIndex(list);
  assert.equal(index.byCardId.get('30'), index.byKey.get('OP01-016'));
  assert.deepEqual(index.search('crew 7').map((c) => c.cardId), ['114']);
});

test('works out keys and pictures, and refuses what is not a list', () => {
  assert.equal(nameKey('Jace, the Mind Sculptor'), 'jacethemindsculptor');
  assert.equal(nameKey('Pokémon Catcher'), 'pokmoncatcher');
  assert.equal(imagePath('', 'magic/', 4, 'Forest'), '');
  assert.equal(imagePath('~', 'magic/', 4, 'Forest'), 'magic/2_forest_homepage.webp');
  assert.deepEqual(printingIdsOf({ printings: [['1'], { cardId: 2 }] }), ['1', '2']);
  assert.deepEqual(unpackDeckCards({ game: 'x', version: '', count: 0, cards: [] }).cards, []);
  assert.throws(() => unpackDeckCards({ error: 'no' }), /Not a deck card list/);
});
