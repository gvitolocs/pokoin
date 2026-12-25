import test from 'node:test';
import assert from 'node:assert/strict';
import { AUTH_SESSION_KEY, readAuthSession, writeAuthSession } from './auth-session.js';

function memoryStore(initial = {}) {
  const values = new Map(Object.entries(initial));
  return {
    getItem: (key) => (values.has(key) ? values.get(key) : null),
    setItem: (key, value) => values.set(key, String(value)),
  };
}

function stored(store) {
  return JSON.parse(store.getItem(AUTH_SESSION_KEY) || 'null');
}

test('a hint written at sign-in stores no role', () => {
  const store = memoryStore();
  writeAuthSession({ uid: 'u1', signedIn: true }, store);
  assert.equal(stored(store).silver, undefined);
  assert.equal(stored(store).admin, undefined);
  assert.equal(readAuthSession(store).silver, false);
  assert.equal(readAuthSession(store).roleRead, false);
});

test('reading a role-less hint back does not turn its defaults into a stated role', () => {
  const store = memoryStore();
  writeAuthSession({ uid: 'u1', signedIn: true }, store);
  writeAuthSession(readAuthSession(store), store);
  assert.equal(stored(store).silver, undefined);
  assert.equal(readAuthSession(store).roleRead, false);
});

test('a read role survives being written back', () => {
  const store = memoryStore();
  const until = new Date(Date.now() + 60_000).toISOString();
  writeAuthSession({ uid: 'u1', signedIn: true, admin: false, silver: true, silverUntil: until }, store);
  assert.equal(stored(store).silver, true);
  writeAuthSession(readAuthSession(store), store);
  assert.equal(stored(store).silver, true);
  assert.equal(readAuthSession(store).roleRead, true);
});

test('a stated non-membership is stored as the answer it is', () => {
  const store = memoryStore();
  writeAuthSession({ uid: 'u1', signedIn: true, admin: false, silver: false, silverUntil: null }, store);
  assert.equal(stored(store).silver, false);
  assert.equal(readAuthSession(store).roleRead, true);
});
