import test from 'node:test';
import assert from 'node:assert/strict';
import { mergeDeskCard } from './card-stub.js';
import {
  isCardSessionFresh,
  markCardSessionFresh,
  peekStoredCardPage,
  rememberStoredCardPage,
  resetCardSessionCache,
} from './card-page-cache.js';

test('mergeDeskCard preserves japaneseName, japaneseSet, and nationality across stub/overlay merges', () => {
  const handoff = {
    id: '282352',
    name: 'Umbreon',
    set: 'Split Earth',
    nationality: 'japanese',
    japaneseName: 'ブラッキー',
    japaneseSet: '裂けた大地',
  };
  const partialOverlay = {
    id: '282352',
    name: 'Umbreon',
    set: 'Split Earth',
    nationality: '',
    japaneseName: '',
    japaneseSet: '',
  };
  const merged = mergeDeskCard(handoff, partialOverlay);
  assert.equal(merged.nationality, 'japanese');
  assert.equal(merged.japaneseName, 'ブラッキー');
  assert.equal(merged.japaneseSet, '裂けた大地');
});

test('card-page-cache tracks session freshness and serves cached card without eviction for large species runs', () => {
  resetCardSessionCache();
  assert.equal(isCardSessionFresh('282352', { lang: 'en', gameId: 'pokemon' }), false);

  rememberStoredCardPage('282352', {
    card: {
      id: '282352',
      name: 'Umbreon',
      nationality: 'japanese',
      japaneseName: 'ブラッキー',
      japaneseSet: '裂けた大地',
    },
    game: 'pokemon',
  }, { lang: 'en', gameId: 'pokemon' });
  markCardSessionFresh('282352', { lang: 'en', gameId: 'pokemon' });

  assert.equal(isCardSessionFresh('282352', { lang: 'en', gameId: 'pokemon' }), true);
  const hit = peekStoredCardPage('282352', { lang: 'en', gameId: 'pokemon' });
  assert.equal(hit?.card?.japaneseName, 'ブラッキー');
  assert.equal(hit?.card?.japaneseSet, '裂けた大地');
});
