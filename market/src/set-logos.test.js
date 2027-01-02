import test from 'node:test';
import assert from 'node:assert/strict';
import { setGamePathSource } from './game.js';
import {
  expansionLogoSrc,
  expansionSymbolSrc,
  expansionSymbolSources,
} from './set-logos.js';

/**
 * Set marks on a satellite game: the audit that found 538 HTTP 404s on
 * /magic/marketplace/sets and a blank dark box on Aether Revolt. The satellite
 * symbol tree was never ingested, so a mark is only ever the URL the catalog
 * stamped — a guessed `/symbols/{slug}.png` is a request that cannot succeed.
 */
const SATELLITE_PATHS = {
  magic: '/magic/marketplace/sets',
  one_piece: '/one-piece/marketplace/sets',
  yugioh: '/yugioh/marketplace/sets',
  riftbound: '/riftbound/marketplace/sets',
};

function onPath(pathname, fn) {
  setGamePathSource(() => pathname);
  try {
    return fn();
  } finally {
    setGamePathSource(null);
  }
}

test('a satellite set with no stamped symbol asks for nothing at all', () => {
  for (const [id, pathname] of Object.entries(SATELLITE_PATHS)) {
    onPath(pathname, () => {
      assert.deepEqual(
        expansionSymbolSources({ slug: 'aether-revolt', name: 'Aether Revolt' }),
        [],
        `${id} must not invent a symbol URL`,
      );
      assert.equal(expansionSymbolSrc({ slug: 'aether-revolt' }), '');
    });
  }
});

test('no satellite slug ever yields a fabricated /symbols/ URL', () => {
  const slugs = [
    'aether-revolt', 'Guildpact', 'murders-at-carufel-manor', 'theros-invasion',
    'op01', 'romance-dawn', 'py', 'starter-deck-legendary-pirates',
  ];
  for (const [id, pathname] of Object.entries(SATELLITE_PATHS)) {
    onPath(pathname, () => {
      for (const slug of slugs) {
        for (const sources of [expansionSymbolSources({ slug }), expansionSymbolSources({ slug, name: slug })]) {
          for (const url of sources) {
            assert.doesNotMatch(url, /\/symbols\//, `${id}/${slug} guessed a symbol URL: ${url}`);
            assert.doesNotMatch(url, /\/card-images\//, `${id}/${slug} used the Pokémon tree: ${url}`);
          }
        }
      }
    });
  }
});

test('a satellite set with a stamped symbol keeps that symbol, cache-busted once', () => {
  onPath(SATELLITE_PATHS.magic, () => {
    assert.deepEqual(
      expansionSymbolSources({ slug: 'op01', defaultSymbolUrl: 'https://cdn.pokoin.com/magic/symbols/op01.png' }),
      ['https://cdn.pokoin.com/magic/symbols/op01.png?v=sv1'],
    );
    assert.deepEqual(
      expansionSymbolSources({ slug: 'op01', symbolImageUrl: '/card-images/one-piece/symbols/op01.png' }),
      ['/card-images/one-piece/symbols/op01.png?v=sv1'],
    );
    assert.deepEqual(
      expansionSymbolSources({ slug: 'op01', expansionSymbolUrl: 'https://cdn.pokoin.com/x/op01.png?v=pinned' }),
      ['https://cdn.pokoin.com/x/op01.png?v=pinned'],
    );
  });
});

test('a blank or whitespace stamped symbol is not a symbol', () => {
  onPath(SATELLITE_PATHS.one_piece, () => {
    assert.deepEqual(expansionSymbolSources({ slug: 'op01', defaultSymbolUrl: '   ' }), []);
    assert.deepEqual(expansionSymbolSources({ slug: '', defaultSymbolUrl: '' }), []);
  });
});

test('a satellite wordmark stays API-stamped: never the Pokémon logo tree', () => {
  onPath(SATELLITE_PATHS.magic, () => {
    assert.equal(expansionLogoSrc({ slug: 'base-set-2', name: 'Base Set 2' }), '');
    assert.equal(
      expansionLogoSrc({ slug: 'op01', logoImageUrl: 'https://cdn.pokoin.com/magic/logos/op01.png' }),
      'https://cdn.pokoin.com/magic/logos/op01.png?v=hd1',
    );
    // A Pokémon-only wordmark slug must not leak onto a satellite set.
    assert.equal(expansionLogoSrc({ slug: 'scarlet-and-violet' }), '');
  });
});

test('Pokémon symbols keep their SVG-then-PNG order and prize-pack stamp', () => {
  onPath('/pokemon/marketplace/sets', () => {
    assert.deepEqual(
      expansionSymbolSources({ slug: 'base-set-2' }),
      ['/card-images/expansions/symbols/base-set-2.png?v=sv1'],
    );
    assert.deepEqual(
      expansionSymbolSources({ slug: 'bright-sages' }),
      [
        '/card-images/expansions/symbols/bright-sages.svg?v=sv1',
        '/card-images/expansions/symbols/bright-sages.png?v=sv1',
      ],
    );
    assert.deepEqual(
      expansionSymbolSources({ slug: 'play-pokemon-prize-pack-series-2021' }),
      ['/expansion-symbols/play-pokemon-prize-pack.png'],
    );
    assert.deepEqual(expansionSymbolSources({ slug: '' }), []);
  });
});

test('a pinned or off-CDN Pokémon symbol URL is used as given', () => {
  onPath('/pokemon/marketplace/sets', () => {
    assert.deepEqual(
      expansionSymbolSources({ slug: 'base-set-2', defaultSymbolUrl: 'https://cdn.example/x.png?v=9' }),
      ['https://cdn.example/x.png?v=9'],
    );
  });
});

test('Pokémon wordmarks still come from the stamped slug tables', () => {
  onPath('/pokemon/marketplace/sets', () => {
    assert.equal(
      expansionLogoSrc({ slug: 'scarlet-and-violet' }),
      '/card-images/expansions/wordmarks/scarlet-and-violet.png?v=hd1',
    );
    assert.equal(expansionLogoSrc({ slug: 'no-such-set' }), '');
    assert.equal(expansionLogoSrc({}), '');
  });
});

test('McDonald\'s Collection 2026 carries printed M26 set badge code', async () => {
  const { default: codes } = await import('./data/set-badge-codes.js');
  assert.equal(codes['mcdonald-s-collection-2026'], 'M26');
});

test('expansionLogoSrc and promoLogoSrc apply hd1 cache buster once without double-versioning', async () => {
  const { promoLogoSrc } = await import('./promo-banners.js');
  onPath('/pokemon/marketplace/sets', () => {
    assert.equal(
      expansionLogoSrc({ slug: 'sv-black-star-promos' }),
      '/card-images/expansions/logos/sv-black-star-promos.png?v=hd1',
    );
    assert.equal(
      expansionLogoSrc({ slug: 'sv-black-star-promos', logoImageUrl: 'https://cdn.pokoin.com/expansions/logos/151.png?v=custom' }),
      'https://cdn.pokoin.com/expansions/logos/151.png?v=custom',
    );
    assert.equal(
      promoLogoSrc({ slug: 'paldea-evolved' }, { pokemon: true }),
      '/card-images/expansions/logos/paldea-evolved.png?v=hd1',
    );
    assert.equal(
      promoLogoSrc({ slug: 'dawn-of-history', logoImageUrl: 'https://cdn.pokoin.com/battle-spirits-saga/expansions/logos/dawn-of-history.png' }),
      'https://cdn.pokoin.com/battle-spirits-saga/expansions/logos/dawn-of-history.png?v=hd1',
    );
  });
});
