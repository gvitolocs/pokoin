import { test } from 'node:test';
import assert from 'node:assert/strict';
import { deckApi } from './deck-api.js';

test('deckApi maps methods to Piece B routes and preserves error status, code, and body', async () => {
  const calls = [];
  const api = deckApi({
    async getJson(url) {
      calls.push(['GET', url]);
      return { decks: [] };
    },
    async postJson(url, body) {
      calls.push(['POST', url, body]);
      return { deck: { id: 'd1', rev: 1 } };
    },
  });

  await api.list();
  await api.get('a/b');
  await api.save({ key: 'local_1', deck: { name: 'Test' } });
  await api.remove({ id: 'd1' });
  await api.share({ id: 'd1', shared: true });

  assert.deepEqual(calls, [
    ['GET', '/api/marketplace-decks'],
    ['GET', '/api/marketplace-decks?id=a%2Fb'],
    ['POST', '/api/marketplace-decks?action=save', { key: 'local_1', deck: { name: 'Test' } }],
    ['POST', '/api/marketplace-decks?action=delete', { id: 'd1' }],
    ['POST', '/api/marketplace-decks?action=share', { id: 'd1', shared: true }],
  ]);

  const errApi = deckApi({
    async getJson() {
      const err = new Error('boom');
      err.status = 404;
      err.body = { error: 'not_found' };
      throw err;
    },
    async postJson() {
      const err = new Error('conflict');
      err.status = 409;
      err.body = { error: 'deck_changed', deck: { id: 'd1', rev: 2 } };
      throw err;
    },
  });

  await assert.rejects(
    () => errApi.get('missing'),
    (e) => e.status === 404 && e.code === 'not_found' && e.body?.error === 'not_found',
  );
  await assert.rejects(
    () => errApi.save({ id: 'd1', rev: 1, deck: {} }),
    (e) => e.status === 409 && e.code === 'deck_changed' && e.body?.deck?.rev === 2,
  );
});
