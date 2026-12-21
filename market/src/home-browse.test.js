import assert from 'node:assert/strict';
import test from 'node:test';
import { createEnglishBrowseState, fillEnglishBrowse, isTipCardName, westernCatalogExpansions } from './home-browse.js';

test('westernCatalogExpansions keeps western sets for Pokemon and falls back to all non-CJK sets for satellite TCGs', () => {
  const pokemon = [
    { slug: 'delta-reign', nationality: 'western' },
    { slug: 'aura-seeker', nationality: 'japanese' },
    { slug: 'cn-set', nationality: 'chinese' },
  ];
  assert.deepEqual(
    westernCatalogExpansions(pokemon).map((row) => row.slug),
    ['delta-reign'],
  );

  const onePiece = [
    { slug: 'op-18', nationality: '' },
    { slug: 'op-17' },
    { slug: 'jp-promo', nationality: 'japanese' },
  ];
  assert.deepEqual(
    westernCatalogExpansions(onePiece).map((row) => row.slug),
    ['op-18', 'op-17'],
  );
});

test('isTipCardName matches a Magic "Tip:" rules card and nothing else', () => {
  assert.equal(isTipCardName('Tip: Cards'), true);
  assert.equal(isTipCardName('tip: drawing the game'), true);
  assert.equal(isTipCardName('  TIP:   Mulligans  '), true);
  assert.equal(isTipCardName('Tips and Tricks'), false);
  assert.equal(isTipCardName('Capsize'), false);
  assert.equal(isTipCardName(''), false);
});

test('fillEnglishBrowse keeps Magic tip cards out of the Marketplace grid', async () => {
  const state = createEnglishBrowseState([{ slug: 'le-a', name: 'Alpha', nationality: 'western' }], () => 0);
  const { cards, hasMore } = await fillEnglishBrowse(state, {
    fetchExpansionPage: async () => ({
      hasMore: false,
      cards: [
        { id: '1', name: 'Tip: Cards', number: '1', set: 'LEA' },
        { id: '2', name: 'Lightning Bolt', number: '136', set: 'LEA' },
        { id: '3', name: 'Counterspell', number: '89', set: 'LEA' },
      ],
    }),
  });
  assert.deepEqual(cards.map((card) => card.name).sort(), ['Counterspell', 'Lightning Bolt']);
  assert.equal(hasMore, false);
});
