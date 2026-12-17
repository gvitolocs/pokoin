import assert from 'node:assert/strict';
import test from 'node:test';
import { westernCatalogExpansions } from './home-browse.js';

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
