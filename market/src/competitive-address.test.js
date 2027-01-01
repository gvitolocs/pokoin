import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { applyRedirect, countRedirectRules } from '../../scripts/write-cloudflare-web-routing.mjs';
import worker from '../../workers/pokoin-web-assets.js';
import { gameHref, gameIdFromHost, setPreferredGame, stripGamePrefix } from './game.js';

const at = (path) => {
  const rule = applyRedirect(path);
  return rule && [rule.code, rule.location];
};

test('the tournament pages live under /competitive, for Pokémon and for every other game', () => {
  for (const path of ['/competitive', '/competitive/', '/competitive/decks/74', '/one-piece/competitive/decklists/6762']) {
    assert.deepEqual(at(path), [200, '/market/app'], path);
  }
  assert.ok(countRedirectRules().dynamic <= 100, 'the host takes at most 100 rules with a pattern');
});

test('every address they had before is forwarded for good, with the rest of the path', () => {
  const moved = [
    ['/marketplace/competitive', '/competitive'],
    ['/marketplace/competitive/', '/competitive'],
    ['/marketplace/competitive/decks/74', '/competitive/decks/74'],
    ['/pokemon/marketplace/competitive/players/9', '/competitive/players/9'],
    ['/pokemon/competitive', '/competitive'],
    ['/one-piece/marketplace/competitive/decks/74', '/one-piece/competitive/decks/74'],
  ];
  for (const [from, to] of moved) assert.deepEqual(at(from), [301, to], from);
  assert.deepEqual(at('/marketplace/sets'), [200, '/market/app'], 'the marketplace itself stays');
});

test('the Worker answers the older Pokémon addresses, and the host sends them to it', async () => {
  const config = readFileSync(new URL('../../wrangler.pokoin-web.jsonc', import.meta.url), 'utf8');
  for (const before of ['/marketplace/competitive', '/pokemon/competitive', '/pokemon/marketplace/competitive']) {
    const answer = await worker.fetch(new Request(`https://pokoin.com${before}/decks?rank=wins`), {}, {});
    assert.equal(answer.status, 301, before);
    assert.equal(answer.headers.get('location'), 'https://pokoin.com/competitive/decks?rank=wins', before);
  }
  for (const pattern of ['/marketplace/competitive/*', '/pokemon/competitive/*', '/pokemon/marketplace/*']) {
    assert.ok(config.includes(`"${pattern}"`), pattern);
  }
});

test('the edge forwards another game with its search', async () => {
  const answer = await worker.fetch(new Request('https://pokoin.com/lorcana/marketplace/competitive/decks?rank=wins'), {}, {});
  assert.equal(answer.status, 301);
  assert.equal(answer.headers.get('location'), 'https://pokoin.com/lorcana/competitive/decks?rank=wins');
});

test('the address says the game: a saved choice does not change a shared Pokémon link', () => {
  const store = new Map();
  globalThis.window = { localStorage: { getItem: (k) => store.get(k) ?? null, setItem: (k, v) => store.set(k, v), removeItem: (k) => store.delete(k) } };
  try {
    setPreferredGame('one_piece');
    assert.equal(gameIdFromHost('pokoin.com', '/competitive/decks/74'), 'pokemon');
    assert.equal(gameIdFromHost('pokoin.com', '/marketplace'), 'one_piece');
    assert.equal(gameIdFromHost('pokoin.com', '/one-piece/competitive'), 'one_piece');
  } finally {
    delete globalThis.window;
  }
  assert.equal(gameHref('/competitive/decks', '/one-piece'), '/one-piece/competitive/decks');
  assert.equal(gameHref('/competitive/decks', '/pokemon'), '/competitive/decks');
  assert.equal(stripGamePrefix('/one-piece/competitive/decks'), '/competitive/decks');
});
