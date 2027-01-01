import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createDeckStore } from './deck-store.js';

function createMemoryStorage() {
  const map = new Map();
  return {
    get length() { return map.size; },
    key(i) { return [...map.keys()][i] ?? null; },
    getItem(k) { return map.has(k) ? map.get(k) : null; },
    setItem(k, v) { map.set(String(k), String(v)); },
    removeItem(k) { map.delete(k); },
    keys() { return [...map.keys()]; },
  };
}

function createFakeTimers() {
  let nextId = 1;
  const tasks = new Map();
  return {
    setTimer(fn, ms) {
      const id = nextId++;
      tasks.set(id, { fn, ms });
      return id;
    },
    clearTimer(id) {
      tasks.delete(id);
    },
    pending() {
      return [...tasks.values()];
    },
    runAll() {
      const list = [...tasks.entries()];
      tasks.clear();
      for (const [, t] of list) t.fn();
    },
  };
}

function createFakeServer() {
  let nextId = 1;
  const rows = new Map();
  const byKey = new Map();
  return {
    rows,
    byKey,
    saves: 0,
    deletes: 0,
    getCalls: 0,
    activeGets: 0,
    maxConcurrentGets: 0,
    getDelayMs: 0,
    failNextSave: null,
    async list() {
      const decks = [...rows.values()].map((d) => ({
        id: d.id,
        rev: d.rev,
        game: d.game,
        name: d.name,
        format: d.format,
        createdAt: d.createdAt,
        updatedAt: d.updatedAt,
        count: d.items.reduce((s, i) => s + i.qty, 0),
        unique: d.items.length,
        fan: d.items.slice(0, 3).map((i) => i.cardId),
      }));
      return { decks };
    },
    async get(id) {
      this.getCalls += 1;
      this.activeGets += 1;
      if (this.activeGets > this.maxConcurrentGets) this.maxConcurrentGets = this.activeGets;
      try {
        if (this.getDelayMs > 0) await new Promise((r) => setTimeout(r, this.getDelayMs));
        const d = rows.get(id);
        if (!d) {
          const err = new Error('Not found');
          err.status = 404;
          throw err;
        }
        return { deck: JSON.parse(JSON.stringify(d)) };
      } finally {
        this.activeGets -= 1;
      }
    },
    async save({ id, rev, key, deck }) {
      this.saves += 1;
      if (this.failNextSave) {
        const fn = this.failNextSave;
        this.failNextSave = null;
        return fn({ id, rev, key, deck });
      }
      if (id && rows.has(id)) {
        const existing = rows.get(id);
        if (rev !== existing.rev) {
          const err = new Error('Deck changed');
          err.status = 409;
          err.code = 'deck_changed';
          err.body = { error: 'deck_changed', deck: JSON.parse(JSON.stringify(existing)) };
          throw err;
        }
        const updated = {
          ...JSON.parse(JSON.stringify(deck)),
          id,
          rev: existing.rev + 1,
          updatedAt: new Date().toISOString(),
        };
        rows.set(id, updated);
        return { deck: JSON.parse(JSON.stringify(updated)) };
      }
      if (!id && key && byKey.has(key)) {
        const existing = rows.get(byKey.get(key));
        if (existing) {
          const err = new Error('Deck changed');
          err.status = 409;
          err.code = 'deck_changed';
          err.body = { error: 'deck_changed', deck: JSON.parse(JSON.stringify(existing)) };
          throw err;
        }
      }
      const newId = `srv_${nextId++}`;
      const created = {
        ...JSON.parse(JSON.stringify(deck)),
        id: newId,
        rev: 1,
        updatedAt: new Date().toISOString(),
      };
      rows.set(newId, created);
      if (key) byKey.set(key, newId);
      return { deck: JSON.parse(JSON.stringify(created)) };
    },
    async remove({ id }) {
      this.deletes += 1;
      rows.delete(id);
      return { ok: true };
    },
    async share({ id, shared }) {
      const existing = rows.get(id);
      const updated = {
        ...existing,
        rev: existing.rev + 1,
        shareId: shared ? `tok_${id}_${existing.rev}` : null,
      };
      rows.set(id, updated);
      return { deck: JSON.parse(JSON.stringify(updated)) };
    },
  };
}

test('drafts live under one localStorage key per deck and autosave after 800 ms', async () => {
  const storage = createMemoryStorage();
  const timers = createFakeTimers();
  const api = createFakeServer();
  const seen = [];
  const store = createDeckStore({
    api,
    storage,
    signedIn: true,
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
  });
  store.subscribe((s) => seen.push(s.status));

  const d1 = store.createDeck({ game: 'one_piece', name: 'Red Luffy' });
  store.createDeck({ game: 'magic', name: 'Mono Red' });
  assert.equal(storage.keys().length, 2);

  // Rapid edits coalesce into a single 800 ms timer per deck.
  store.updateDeck(d1.id, { name: 'Red Luffy v2' });
  store.updateDeck(d1.id, { name: 'Red Luffy v3' });
  assert.equal(timers.pending().every((t) => t.ms === 800), true);
  assert.equal(api.saves, 0);

  timers.runAll();
  await store.flush();
  assert.equal(api.saves, 2);
  assert.ok(seen.includes('saved'));
});

test('undo and redo support 100 steps and respect the cap', () => {
  const storage = createMemoryStorage();
  const store = createDeckStore({ storage, signedIn: false });
  store.createDeck({ game: 'pokemon', name: 'Step 0' });

  for (let i = 1; i <= 105; i += 1) {
    store.updateDeck({ name: `Step ${i}` });
  }

  let steps = 0;
  while (store.getState().canUndo) {
    store.undo();
    steps += 1;
  }
  assert.equal(steps, 100);
  assert.equal(store.getState().activeDeck.name, 'Step 5');

  store.redo();
  assert.equal(store.getState().activeDeck.name, 'Step 6');
});

test('409 conflict supports keep_mine and take_saved', async () => {
  const storage = createMemoryStorage();
  const api = createFakeServer();
  const store = createDeckStore({ api, storage, signedIn: true });

  const d = store.createDeck({ game: 'one_piece', name: 'V1' });
  await store.flush();
  const serverId = store.getState().decks[0].serverId;

  // Another tab saves rev 2.
  api.rows.set(serverId, { ...api.rows.get(serverId), name: 'Remote V2', rev: 2 });

  // Local edits and tries to save with stale rev 1.
  store.updateDeck(d.id, { name: 'Local V2' });
  await store.flush();
  assert.equal(store.getState().status, 'conflict');
  assert.equal(store.getState().activeConflict.remote.name, 'Remote V2');

  // Keep mine pushes local name using remote rev 2 -> becomes rev 3.
  await store.resolveConflict(d.id, 'keep_mine');
  assert.equal(store.getState().status, 'saved');
  assert.equal(api.rows.get(serverId).name, 'Local V2');
  assert.equal(api.rows.get(serverId).rev, 3);

  // Trigger another conflict and take_saved.
  api.rows.set(serverId, { ...api.rows.get(serverId), name: 'Remote V4', rev: 4 });
  store.updateDeck(d.id, { name: 'Local V4' });
  await store.flush();
  assert.equal(store.getState().status, 'conflict');
  await store.resolveConflict(d.id, 'take_saved');
  assert.equal(store.getState().activeDeck.name, 'Remote V4');
  assert.equal(store.getState().dirty, false);
});

test('offline and error states preserve changes and retry on recovery', async () => {
  const storage = createMemoryStorage();
  const api = createFakeServer();
  let online = false;
  const store = createDeckStore({
    api,
    storage,
    signedIn: true,
    isOnline: () => online,
  });

  const d = store.createDeck({ game: 'magic', name: 'Offline Deck' });
  await store.flush();
  assert.equal(store.getState().status, 'offline');
  assert.equal(store.getState().dirty, true);

  online = true;
  api.failNextSave = async () => {
    const err = new Error('Boom');
    err.status = 500;
    throw err;
  };
  await store.handleOnline();
  assert.equal(store.getState().status, 'error');
  assert.equal(store.getState().dirty, true);

  store.updateDeck(d.id, { name: 'Recovered Deck' });
  await store.flush();
  assert.equal(store.getState().status, 'saved');
  assert.equal(api.rows.size, 1);
  assert.equal([...api.rows.values()][0].name, 'Recovered Deck');
});

test('sign-in hand-over pushes device decks without doubles across retries', async () => {
  const storage = createMemoryStorage();
  const api = createFakeServer();

  // Build signed out on device.
  const s1 = createDeckStore({ api, storage, signedIn: false });
  s1.createDeck({ game: 'digimon', name: 'Local Omni', createdAt: '2027-01-01T00:00:00.000Z' });
  s1.dispose();

  // Server already has one unrelated deck.
  api.rows.set('srv_existing', {
    id: 'srv_existing',
    rev: 1,
    game: 'pokemon',
    name: 'Cloud Deck',
    format: 'standard',
    note: '',
    items: [],
    createdAt: '2026-12-01T00:00:00.000Z',
    updatedAt: '2026-12-01T00:00:00.000Z',
  });

  // Reload and sign in twice; still exactly 2 server decks, no doubles.
  const s2 = createDeckStore({ api, storage, signedIn: false });
  await s2.syncOnSignIn();
  await s2.syncOnSignIn();
  assert.equal(api.rows.size, 2);
  assert.equal(s2.getState().decks.length, 2);
});

test('never loses a change when the page ends between every two steps', async () => {
  const storage = createMemoryStorage();
  const api = createFakeServer();

  // Step 1: create deck signed out, kill page.
  let store = createDeckStore({ api, storage, signedIn: false });
  const created = store.createDeck({ game: 'one_piece', name: 'Kill Test', items: [{ key: 'OP01-016', qty: 1, section: 'main' }] });
  store.dispose();

  // Step 2: reload, edit, kill page.
  store = createDeckStore({ api, storage, signedIn: false });
  assert.equal(store.getState().decks.length, 1);
  store.updateDeck(created.id, { items: [{ key: 'OP01-016', qty: 2, section: 'main' }] });
  store.dispose();

  // Step 3: reload, sign in, start save that commits server-side then fails to return, kill page.
  api.failNextSave = async (req) => {
    const saved = await api.save(req);
    assert.ok(saved.deck.id);
    throw new TypeError('Failed to fetch');
  };
  store = createDeckStore({ api, storage, signedIn: true });
  await store.syncOnSignIn();
  store.dispose();

  // Step 4: reload, sign in again — must match the committed deck with NO duplicate!
  store = createDeckStore({ api, storage, signedIn: true });
  await store.syncOnSignIn();
  assert.equal(api.rows.size, 1);
  assert.equal([...api.rows.values()][0].items[0].qty, 2);

  // Step 5: edit while offline, kill page.
  store.updateDeck(store.getState().decks[0].localId, { items: [{ key: 'OP01-016', qty: 4, section: 'main' }] });
  store.dispose();

  // Step 6: reload, flush — final qty 4 reaches the server.
  store = createDeckStore({ api, storage, signedIn: true });
  await store.flush();
  assert.equal(api.rows.size, 1);
  assert.equal([...api.rows.values()][0].items[0].qty, 4);

  // Step 7: share & unshare.
  const id = store.getState().decks[0].localId;
  const shared = await store.shareDeck(id, true);
  assert.ok(shared.shareId);
  const unshared = await store.shareDeck(id, false);
  assert.equal(unshared.shareId, null);

  // Step 8: delete fails offline, kill page, reload online finishes deleting.
  let online = false;
  store.dispose();
  store = createDeckStore({ api, storage, signedIn: true, isOnline: () => online });
  await store.deleteDeck(id);
  assert.equal(store.getState().decks.length, 0);
  assert.equal(api.rows.size, 1);
  store.dispose();

  online = true;
  store = createDeckStore({ api, storage, signedIn: true, isOnline: () => online });
  await store.flush();
  assert.equal(api.rows.size, 0);
  assert.equal(storage.keys().length, 0);
});

test('account ownership isolates drafts between person A, signed out, and person B', async () => {
  const storage = createMemoryStorage();
  const apiA = createFakeServer();
  const apiB = createFakeServer();

  // Person A signs in and creates a deck.
  const sA = createDeckStore({ api: apiA, storage, signedIn: true, uid: 'uid_a' });
  sA.createDeck({ game: 'one_piece', name: 'A Deck' });
  await sA.flush();
  assert.equal(sA.getState().decks.length, 1);
  // Sign out: A's deck disappears.
  await sA.setSignedIn(false);
  assert.equal(sA.getState().decks.length, 0);
  sA.dispose();

  // Person B signs in: sees and sends nothing of A.
  const sB = createDeckStore({ api: apiB, storage, signedIn: false });
  await sB.setSignedIn(true, 'uid_b');
  assert.equal(sB.getState().decks.length, 0);
  assert.equal(apiB.saves, 0);
  sB.createDeck({ game: 'magic', name: 'B Deck' });
  await sB.flush();
  assert.equal(sB.getState().decks.length, 1);
  sB.dispose();

  // Person A signs back in and finds their deck again (and not B's).
  const sA2 = createDeckStore({ api: apiA, storage, signedIn: false });
  await sA2.setSignedIn(true, 'uid_a');
  assert.deepEqual(sA2.getState().decks.map((d) => d.deck.name), ['A Deck']);
  sA2.dispose();
});

test('lost first save response + edit sends key, auto-recovers 409 rev 1 without conflict', async () => {
  const storage = createMemoryStorage();
  const api = createFakeServer();
  const store = createDeckStore({ api, storage, signedIn: true, uid: 'uid_a' });
  const created = store.createDeck({ game: 'one_piece', name: 'First', items: [{ key: 'OP01-016', qty: 1, section: 'main' }] });

  // Server commits the first save with key=localId, then response drops.
  api.failNextSave = async (req) => {
    assert.equal(req.key, created.id);
    await api.save(req);
    throw new TypeError('Failed to fetch');
  };
  await store.flush();
  assert.equal(api.rows.size, 1);
  assert.equal(store.getState().status, 'offline');

  // User edits locally before retry.
  store.updateDeck(created.id, { name: 'First Edited', items: [{ key: 'OP01-016', qty: 4, section: 'main' }] });
  await store.flush();

  // No conflict shown, no duplicate created, edited deck saved at rev 2.
  assert.equal(store.getState().status, 'saved');
  assert.equal(store.getState().activeConflict, null);
  assert.equal(api.rows.size, 1);
  const saved = [...api.rows.values()][0];
  assert.equal(saved.name, 'First Edited');
  assert.equal(saved.rev, 2);
  assert.equal(saved.items[0].qty, 4);
});

test('sync reloads higher-rev clean decks, removes vanished clean decks, re-creates vanished dirty decks, max 4 gets', async () => {
  const storage = createMemoryStorage();
  const api = createFakeServer();
  api.getDelayMs = 15;

  const store = createDeckStore({ api, storage, signedIn: true, uid: 'uid_a' });
  const cleanUpdated = store.createDeck({ game: 'magic', name: 'Clean Upd' });
  const cleanGone = store.createDeck({ game: 'magic', name: 'Clean Gone' });
  const dirtyGone = store.createDeck({ game: 'magic', name: 'Dirty Gone' });
  await store.flush();

  const idUpd = store.getState().decks.find((d) => d.localId === cleanUpdated.id).serverId;
  const idGone = store.getState().decks.find((d) => d.localId === cleanGone.id).serverId;
  const idDirty = store.getState().decks.find((d) => d.localId === dirtyGone.id).serverId;

  // Remote state changes: higher rev on idUpd, deleted idGone & idDirty, plus 6 new decks.
  api.rows.set(idUpd, { ...api.rows.get(idUpd), name: 'Clean Upd Remote', rev: 5 });
  api.rows.delete(idGone);
  api.rows.delete(idDirty);
  for (let i = 1; i <= 6; i += 1) {
    api.rows.set(`srv_new_${i}`, {
      id: `srv_new_${i}`,
      rev: 1,
      game: 'pokemon',
      name: `Remote ${i}`,
      format: 'standard',
      items: [],
      createdAt: '2027-01-01T00:00:00.000Z',
      updatedAt: '2027-01-01T00:00:00.000Z',
    });
  }

  // Dirty the vanished deck locally.
  store.updateDeck(dirtyGone.id, { name: 'Dirty Gone Kept' });
  await store.syncOnSignIn();

  const names = store.getState().decks.map((d) => d.deck.name);
  assert.ok(names.includes('Clean Upd Remote'));
  assert.ok(!names.includes('Clean Gone'));
  assert.ok(names.includes('Dirty Gone Kept'));
  assert.equal(names.filter((n) => n.startsWith('Remote ')).length, 6);
  assert.ok(api.maxConcurrentGets <= 4, `maxConcurrentGets was ${api.maxConcurrentGets}`);
});

test('409 without deck body loads remote via api.get and keep_mine never resends old rev', async () => {
  const storage = createMemoryStorage();
  const api = createFakeServer();
  const sentRevs = [];
  const origSave = api.save.bind(api);
  api.save = async (req) => {
    if (req.id) sentRevs.push(req.rev);
    return origSave(req);
  };

  const store = createDeckStore({ api, storage, signedIn: true, uid: 'uid_a' });
  const d = store.createDeck({ game: 'one_piece', name: 'V1' });
  await store.flush();
  const serverId = store.getState().decks[0].serverId;

  api.rows.set(serverId, { ...api.rows.get(serverId), name: 'Remote V2', rev: 2 });
  api.failNextSave = async () => {
    const err = new Error('conflict');
    err.status = 409;
    err.code = 'deck_changed';
    err.body = { error: 'deck_changed' }; // No deck included.
    throw err;
  };

  store.updateDeck(d.id, { name: 'Local V2' });
  await store.flush();
  assert.equal(store.getState().status, 'conflict');
  assert.equal(store.getState().activeConflict.remote.name, 'Remote V2');
  assert.equal(store.getState().activeConflict.remote.rev, 2);

  sentRevs.length = 0;
  await store.resolveConflict(d.id, 'keep_mine');
  assert.deepEqual(sentRevs, [2]);
  assert.equal(store.getState().status, 'saved');
});

test('storage refusal sets storage: failed, never pretends saved offline, still sends to account', async () => {
  const brokenStorage = {
    get length() { return 0; },
    key() { return null; },
    getItem() { return null; },
    setItem() { throw new Error('QuotaExceededError'); },
    removeItem() {},
  };
  const api = createFakeServer();
  const store = createDeckStore({ api, storage: brokenStorage, signedIn: false, uid: null });

  store.createDeck({ game: 'magic', name: 'In Memory' });
  assert.equal(store.getState().storage, 'failed');
  assert.notEqual(store.getState().status, 'saved');
  assert.equal(store.getState().decks.length, 1);

  await store.setSignedIn(true, 'uid_a');
  assert.equal(api.rows.size, 1);
  assert.equal([...api.rows.values()][0].name, 'In Memory');
});

test('storage event adopts another tab update when local draft has no unsent changes', async () => {
  const storage = createMemoryStorage();
  const api = createFakeServer();
  const listeners = new Map();
  const eventTarget = {
    addEventListener(type, fn) { listeners.set(type, fn); },
    removeEventListener(type) { listeners.delete(type); },
  };

  const store = createDeckStore({ api, storage, signedIn: true, uid: 'uid_a', eventTarget });
  const d = store.createDeck({ game: 'pokemon', name: 'Tab 1' });
  await store.flush();
  assert.equal(store.getState().dirty, false);

  const key = `pokoin:deck:draft:${d.id}`;
  const updatedDraft = JSON.parse(storage.getItem(key));
  updatedDraft.rev = 2;
  updatedDraft.deck.rev = 2;
  updatedDraft.deck.name = 'Tab 2';
  storage.setItem(key, JSON.stringify(updatedDraft));

  let notified = 0;
  store.subscribe(() => { notified += 1; });
  listeners.get('storage')({ key, newValue: storage.getItem(key) });

  assert.equal(store.getState().decks[0].deck.name, 'Tab 2');
  assert.ok(notified >= 1);

  // When local draft IS dirty, storage event must not overwrite unsent changes.
  store.updateDeck(d.id, { name: 'Local Unsent' });
  const other = JSON.parse(storage.getItem(key));
  other.deck.name = 'Other Tab Clobber';
  listeners.get('storage')({ key, newValue: JSON.stringify(other) });
  assert.equal(store.getState().decks[0].deck.name, 'Local Unsent');
  store.dispose();
  assert.equal(listeners.size, 0);
});

test('signed out, two tabs with the same deck keep each other\'s changes', () => {
  const storage = createMemoryStorage();
  const tabs = [];
  const open = () => {
    const mine = {
      ...storage,
      get length() { return storage.length; },
      setItem(key, value) {
        storage.setItem(key, value);
        for (const other of tabs) if (other.storage !== mine) other.store.handleStorageEvent({ key, newValue: value });
      },
      removeItem(key) {
        storage.removeItem(key);
        for (const other of tabs) if (other.storage !== mine) other.store.handleStorageEvent({ key, newValue: null });
      },
    };
    const store = createDeckStore({ storage: mine, signedIn: false });
    tabs.push({ storage: mine, store });
    return store;
  };
  const first = open();
  const { id } = first.createDeck({ game: 'one_piece', name: 'A' });
  const second = open();
  const add = (key) => (deck) => ({ ...deck, items: [...deck.items, { key, cardId: '1', name: key, section: 'main', qty: 1 }] });
  second.updateDeck(id, add('B-1'));
  first.updateDeck(id, add('A-1'));
  for (const store of [first, second]) {
    assert.deepEqual(store.getState().decks.find((d) => d.localId === id).deck.items.map((i) => i.key), ['B-1', 'A-1']);
  }
  first.deleteDeck(id);
  assert.equal(second.getState().decks.some((d) => d.localId === id), false);
});
