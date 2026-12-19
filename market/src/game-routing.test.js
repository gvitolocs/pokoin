import test from 'node:test';
import assert from 'node:assert/strict';
import {
  game,
  gameBasename,
  gameHref,
  gameIdFromHost,
  gameIdFromPath,
  gamePublicPath,
  gameSwitchReloads,
  isCrossGameHome,
  isMarketplaceHomePath,
  isPokemonPrefixedPath,
  pathUsesPreferredGame,
  setGamePathSource,
  setPreferredGame,
  stripGamePrefix,
} from './game.js';

function withBrowser(pathname, fn) {
  const store = new Map();
  const prevWin = globalThis.window;
  globalThis.window = {
    location: { hostname: 'pokoin.com', pathname },
    localStorage: {
      getItem: (k) => (store.has(k) ? store.get(k) : null),
      setItem: (k, v) => store.set(k, String(v)),
      removeItem: (k) => store.delete(k),
    },
  };
  setGamePathSource(() => globalThis.window.location.pathname);
  try {
    return fn(store);
  } finally {
    setGamePathSource(null);
    if (prevWin === undefined) delete globalThis.window;
    else globalThis.window = prevWin;
  }
}

test('/pokemon/marketplace is explicit Pokémon while /pokemon/<species> stays species redirect', () => {
  assert.equal(isPokemonPrefixedPath('/pokemon/marketplace'), true);
  assert.equal(isPokemonPrefixedPath('/pokemon/marketplace/en/cards/286208/umbreon'), true);
  assert.equal(isPokemonPrefixedPath('/pokemon/product/box'), true);
  assert.equal(isPokemonPrefixedPath('/pokemon'), false);
  assert.equal(isPokemonPrefixedPath('/pokemon/charizard'), false);

  assert.equal(gameIdFromPath('/pokemon/marketplace'), 'pokemon');
  assert.equal(gameIdFromPath('/pokemon/charizard'), '');
  assert.equal(stripGamePrefix('/pokemon/marketplace'), '/marketplace');
  assert.equal(stripGamePrefix('/pokemon/marketplace/sets/base-set'), '/marketplace/sets/base-set');
  assert.equal(stripGamePrefix('/pokemon/charizard'), '/pokemon/charizard');
  assert.equal(isMarketplaceHomePath('/pokemon/marketplace'), true);
  assert.equal(isMarketplaceHomePath('/marketplace'), true);
  assert.equal(isMarketplaceHomePath('/one-piece/marketplace'), true);
  assert.equal(gameBasename('/pokemon/marketplace'), '/pokemon');
  assert.equal(gamePublicPath('pokemon'), '/pokemon/marketplace');
  assert.equal(gamePublicPath('one_piece'), '/one-piece/marketplace');
});

test('/marketplace defaults to the searchbar TCG while /pokemon/marketplace pins Pokémon and deep links stay Pokémon', () => {
  withBrowser('/marketplace', () => {
    // Default new visitor -> Pokémon
    assert.equal(game().id, 'pokemon');

    // Select One Piece in searchbar
    setPreferredGame('one_piece');
    assert.equal(game().id, 'one_piece');
    assert.equal(gameIdFromHost('pokoin.com', '/marketplace'), 'one_piece');
    assert.equal(gameIdFromHost('pokoin.com', '/mypokoin'), 'one_piece');
    assert.equal(gameIdFromHost('pokoin.com', '/wallet'), 'one_piece');
    assert.equal(gameIdFromHost('pokoin.com', '/marketplace/search'), 'one_piece');

    // In-game links from /marketplace keep the active searchbar TCG
    assert.equal(gameHref('/marketplace/sets/op01'), '/one-piece/marketplace/sets/op01');
    assert.equal(gameHref('/marketplace/search'), '/one-piece/marketplace/search');

    // Explicit /pokemon/marketplace always resolves to Pokémon even when searchbar had One Piece
    assert.equal(gameIdFromHost('pokoin.com', '/pokemon/marketplace'), 'pokemon');
    assert.equal(isCrossGameHome('/marketplace', '/pokemon/marketplace'), true);
    assert.equal(gameSwitchReloads('/marketplace', '/pokemon/marketplace'), false);

    // Navigating from a One Piece card back to /marketplace via Pokoin logo stays One Piece with zero reload
    assert.equal(gameSwitchReloads('/one-piece/marketplace/en/cards/999', '/marketplace'), false);

    // Shared unprefixed Pokémon card deep link still opens as Pokémon
    assert.equal(pathUsesPreferredGame('/marketplace/en/cards/286208/umbreon'), false);
    assert.equal(gameIdFromHost('pokoin.com', '/marketplace/en/cards/286208/umbreon'), 'pokemon');
  });
});
