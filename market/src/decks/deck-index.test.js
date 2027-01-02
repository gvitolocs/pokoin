import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  buildDeckIndex,
  clearDeckCardsCache,
  foldText,
  loadDeckCards,
  prepareOwned,
} from './deck-index.js';

/** A test row as a card. */
function toCard([key, name, kind, cost, colors, stats, cardId, number, set, image, printings]) {
  return { key, name, kind, cost, colors, stats, cardId, number, set, image, printings };
}

function makePayload(rows, version = 'v1', game = 'one_piece') {
  return { game, version, count: rows.length, cards: rows.map(toCard) };
}

/** A one-card list as the server sends it. */
function served(name, version) {
  return {
    game: 'one_piece',
    version,
    count: 1,
    images: 'one-piece/',
    cards: [{ name, key: 'K1', kind: 'character', cost: 1, colors: ['Red'], n: 1 }],
    printings: { id: [2], number: ['OP01-016'], set: ['RD'], image: ['~'] },
  };
}

function makeFakeCaches() {
  const store = new Map();
  return {
    async open() {
      return {
        async match(url) {
          const hit = store.get(url);
          if (!hit) return undefined;
          return {
            async json() {
              return JSON.parse(hit);
            },
          };
        },
        async put(url, res) {
          const txt = typeof res.text === 'function' ? await res.text() : JSON.stringify(res);
          store.set(url, txt);
        },
        async delete(url) {
          return store.delete(url);
        },
        async keys() {
          return [...store.keys()].map((url) => ({ url }));
        },
      };
    },
    _store: store,
  };
}

test('foldText removes accents, lowercases, and normalizes punctuation', () => {
  assert.equal(foldText('Pokémon: Édition—Ex!'), 'pokemon edition ex');
  assert.equal(foldText('OP01-016'), 'op01 016');
});

test('search ranks exact number first, then name prefix, then other word matches', () => {
  const idx = buildDeckIndex(makePayload([
    ['A1', 'Super Nami', 'character', 3, ['Red'], {}, '1', 'OP02-010', 'Paramount War', '', [['1', 'OP02-010', 'PW', '']]],
    ['A2', 'Nami', 'character', 1, ['Red'], {}, '2', 'OP01-016', 'Romance Dawn', '', [['2', 'OP01-016', 'RD', '']]],
    ['A3', 'Luffy', 'leader', 0, ['Red'], {}, '3', 'OP01-001', 'OP01-016 Promo', '', [['3', 'OP01-001', 'Promo', '']]],
    ['A4', 'Pokémon Catcher', 'trainer', 2, ['Blue'], {}, '4', 'SV1-100', 'Base', '', [['4', 'SV1-100', 'Base', '']]],
  ]));

  const numHits = idx.search('OP01-016');
  assert.equal(numHits[0].key, 'A2');

  const compactNum = idx.search('op01016');
  assert.equal(compactNum[0].key, 'A2');

  const nameHits = idx.search('nami');
  assert.deepEqual(nameHits.map((c) => c.key), ['A2', 'A1']);

  const foldedHit = idx.search('pokemon');
  assert.equal(foldedHit[0].key, 'A4');

  // Every query word must match start of a word (no mid-word match like "ami").
  assert.equal(idx.search('ami').length, 0);
  assert.equal(idx.search('romance nami').length, 1);
});

test('filters by kinds, colours, cost (including 7+), owned, section, and sorts', () => {
  const idx = buildDeckIndex(makePayload([
    ['L1', 'Luffy', 'leader', 0, ['Red', 'Green'], {}, '10', 'OP01-001', 'RD', '', [['10']]],
    ['C1', 'Zoro', 'character', 3, ['Red'], {}, '11', 'OP01-025', 'RD', '', [['11'], ['110']]],
    ['C2', 'Sanji', 'character', 2, ['Red', 'Blue'], {}, '12', 'OP01-013', 'RD', '', [['12']]],
    ['C3', 'Kaido', 'character', 9, ['Purple'], {}, '13', 'OP01-094', 'RD', '', [['13']]],
  ]));

  assert.deepEqual(idx.search('', { kinds: ['leader'] }).map((c) => c.key), ['L1']);
  assert.deepEqual(idx.search('', { colours: ['Red'], colorMode: 'within' }).map((c) => c.key), ['C1']);
  assert.deepEqual(idx.search('', { colours: ['Red'], colorMode: 'any' }).map((c) => c.key), ['L1', 'C2', 'C1']);
  assert.deepEqual(idx.search('', { cost: '7+' }).map((c) => c.key), ['C3']);
  assert.deepEqual(idx.search('', { cost: [0, 3] }).map((c) => c.key), ['L1', 'C1']);
  assert.deepEqual(idx.search('', { owned: { 110: 2 } }).map((c) => c.key), ['C1']);
  assert.deepEqual(idx.search('', { section: 'leader' }).map((c) => c.key), ['L1']);
  assert.deepEqual(idx.search('', null, 'cost').map((c) => c.key), ['L1', 'C2', 'C1', 'C3']);
  assert.deepEqual(idx.search('', null, 'cost-desc').map((c) => c.key), ['C3', 'C1', 'C2', 'L1']);
});

test('loadDeckCards uses memory, then Cache Storage by version, then network', async () => {
  clearDeckCardsCache();
  const cachesApi = makeFakeCaches();
  let calls = 0;
  const fetchFn = async (url) => {
    calls += 1;
    const version = url.includes('v=v2') ? 'v2' : 'v1';
    return {
      ok: true,
      async json() {
        return served('Nami', version);
      },
    };
  };

  const first = await loadDeckCards('one_piece', { fetchFn, cachesApi, version: 'v1' });
  assert.equal(calls, 1);
  assert.equal(first.version, 'v1');

  // Memory hit.
  const second = await loadDeckCards('one_piece', { fetchFn, cachesApi, version: 'v1' });
  assert.equal(calls, 1);
  assert.equal(second, first);

  // Clear memory -> Cache Storage hit.
  clearDeckCardsCache('one_piece');
  const third = await loadDeckCards('one_piece', { fetchFn, cachesApi, version: 'v1' });
  assert.equal(calls, 1);
  assert.equal(third.count, 1);

  // Version bump -> network hit.
  const fourth = await loadDeckCards('one_piece', { fetchFn, cachesApi, version: 'v2' });
  assert.equal(calls, 2);
  assert.equal(fourth.version, 'v2');
  clearDeckCardsCache();
});

test('30,000-card search completes well under 60 ms (target < 16 ms)', () => {
  const colors = ['Red', 'Blue', 'Green', 'Purple', 'Yellow', 'Black'];
  const kinds = ['character', 'event', 'stage', 'leader'];
  const sets = ['Romance Dawn', 'Paramount War', 'Pillars of Strength', 'Kingdoms of Intrigue', 'Awakening'];
  const names = ['Luffy', 'Zoro', 'Nami', 'Sanji', 'Chopper', 'Robin', 'Brook', 'Franky', 'Jinbe', 'Shanks', 'Ace', 'Sabo'];

  const rows = new Array(30000);
  for (let i = 0; i < 30000; i += 1) {
    const nm = `${names[i % names.length]} Variant ${i}`;
    const num = `OP${String((i % 9) + 1).padStart(2, '0')}-${String(i).padStart(5, '0')}`;
    rows[i] = [num, nm, kinds[i % kinds.length], i % 10, [colors[i % colors.length]], {}, String(i), num, sets[i % sets.length], '', []];
  }
  const idx = buildDeckIndex(makePayload(rows, 'bench'));

  const start = performance.now();
  const hits = idx.search('nami dawn', { kinds: ['stage'], colours: ['Green'] }, 'cost');
  const elapsed = performance.now() - start;

  console.log(`deck-index 30k search: ${elapsed.toFixed(2)} ms (${hits.length} hits)`);
  assert.ok(hits.length > 0);
  assert.ok(elapsed < 60, `Search took ${elapsed.toFixed(2)} ms (limit 60 ms)`);
});

test('loadDeckCards returns stored list immediately, revalidates in background, keeps only newest', async () => {
  clearDeckCardsCache();
  const cachesApi = makeFakeCaches();
  let versionOnServer = 'v1';
  let networkCalls = 0;
  let shouldFail = false;

  const fetchFn = async () => {
    networkCalls += 1;
    if (shouldFail) throw new TypeError('offline');
    const v = versionOnServer;
    const cardName = v === 'v2' ? 'Nami Updated' : 'Nami Old';
    return {
      ok: true,
      async json() {
        return served(cardName, v);
      },
    };
  };

  // Seed cache with v1.
  const first = await loadDeckCards('one_piece', { fetchFn, cachesApi });
  assert.equal(first.version, 'v1');
  assert.equal(networkCalls, 1);

  // Server moves to v2; clear memory so we hit Cache Storage.
  clearDeckCardsCache('one_piece');
  versionOnServer = 'v2';
  let updatedIndex = null;
  let resolveUpdate;
  const updatePromise = new Promise((r) => { resolveUpdate = r; });

  const immediate = await loadDeckCards('one_piece', {
    fetchFn,
    cachesApi,
    onUpdate(next) {
      updatedIndex = next;
      resolveUpdate(next);
    },
  });
  assert.equal(immediate.version, 'v1');
  assert.equal(immediate.cards[0].name, 'Nami Old');

  await updatePromise;
  assert.equal(updatedIndex.version, 'v2');
  assert.equal(updatedIndex.cards[0].name, 'Nami Updated');
  assert.equal(cachesApi._store.size, 1);

  // Offline: stored v2 list still loads cleanly.
  clearDeckCardsCache('one_piece');
  shouldFail = true;
  const offline = await loadDeckCards('one_piece', { fetchFn, cachesApi });
  assert.equal(offline.version, 'v2');
  clearDeckCardsCache();
});

test('prepareOwned builds reusable matcher without rebuilding per search', () => {
  const idx = buildDeckIndex(makePayload([
    ['C1', 'Zoro', 'character', 3, ['Red'], {}, '11', 'OP01-025', 'RD', '', [['11'], ['110']]],
    ['C2', 'Sanji', 'character', 2, ['Red'], {}, '12', 'OP01-013', 'RD', '', [['12']]],
  ]));
  const counts = { 110: 2 };
  const matcher = prepareOwned(counts);
  counts[12] = 1; // Mutating original after prepareOwned must not change prepared matcher.

  assert.deepEqual(idx.search('', { owned: matcher }).map((c) => c.key), ['C1']);
  assert.deepEqual(idx.search('zoro', { owned: matcher }).map((c) => c.key), ['C1']);
});

test('filters Dragon Ball cards by stats.line so formats never mix', () => {
  const idx = buildDeckIndex(makePayload([
    ['FB01-001', 'Goku', 'leader', 0, ['Red'], { line: 'fusion_world' }, '1', 'FB01-001', 'Awakened Pulse', '', []],
    ['FB01-010', 'Vegeta', 'battle', 2, ['Red'], { line: 'fusion_world' }, '2', 'FB01-010', 'Awakened Pulse', '', []],
    ['BT1-001', 'Son Goku', 'leader', 0, ['Red'], { line: 'masters' }, '3', 'BT1-001', 'Galactic Battle', '', []],
    ['BT1-010', 'Broly', 'z-unison', 3, ['Green'], { line: 'masters' }, '4', 'BT1-010', 'Galactic Battle', '', []],
  ], 'v1', 'dragon_ball_super'));

  assert.deepEqual(idx.search('', { line: 'fusion_world' }).map((c) => c.key), ['FB01-001', 'FB01-010']);
  assert.deepEqual(idx.search('', { line: 'masters' }).map((c) => c.key), ['BT1-010', 'BT1-001']);
});
