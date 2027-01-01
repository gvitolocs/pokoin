/**
 * Framework-free deck store: per-account local drafts in localStorage (one key
 * per deck), 800 ms debounced autosave via an injected API, idempotent create
 * keys, 100-step undo/redo, offline/storage-failure/error states, 409 conflict
 * resolution, cross-tab storage sync, and bounded concurrent sign-in hand-over.
 */

const DRAFT_PREFIX = 'pokoin:deck:draft:';
const MAX_HISTORY = 100;
const DEFAULT_DEBOUNCE_MS = 800;
const MAX_CONCURRENT_GETS = 4;

function clone(value) {
  if (value === undefined) return undefined;
  return JSON.parse(JSON.stringify(value));
}

function defaultIdGen() {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return `local_${crypto.randomUUID()}`;
  }
  return `local_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 10)}`;
}

function defaultStorage() {
  try {
    return typeof localStorage !== 'undefined' ? localStorage : null;
  } catch {
    return null;
  }
}

function defaultEventTarget() {
  return typeof window !== 'undefined' ? window : null;
}

function storageKey(localId) {
  return `${DRAFT_PREFIX}${localId}`;
}

function isNetworkError(err) {
  if (!err) return false;
  if (err.offline === true) return true;
  if (err.name === 'TypeError' && /fetch|network/i.test(String(err.message || ''))) return true;
  return /network|offline|failed to fetch/i.test(String(err.message || ''));
}

function isConflictError(err) {
  return err?.status === 409
    || err?.code === 'deck_changed'
    || err?.body?.error === 'deck_changed'
    || err?.body?.code === 'deck_changed';
}

function readAllDrafts(storage) {
  const out = new Map();
  if (!storage) return out;
  const byServerKey = new Map();
  for (let i = 0; i < storage.length; i += 1) {
    const key = storage.key(i);
    if (!key || !key.startsWith(DRAFT_PREFIX)) continue;
    try {
      const raw = storage.getItem(key);
      if (!raw) continue;
      const draft = JSON.parse(raw);
      if (!draft || !draft.localId) continue;
      if (draft.owner === undefined) draft.owner = null;
      if (draft.serverId) {
        const sKey = `${draft.owner ?? ''}::${draft.serverId}`;
        const prev = byServerKey.get(sKey);
        if (prev) {
          const keepCurrent = (draft.dirty && !prev.dirty)
            || (draft.dirty === prev.dirty && String(draft.updatedAt || '') > String(prev.updatedAt || ''));
          if (!keepCurrent) continue;
          out.delete(prev.localId);
        }
        byServerKey.set(sKey, draft);
      }
      out.set(draft.localId, draft);
    } catch {
      // Ignore corrupt entry without breaking other drafts.
    }
  }
  return out;
}

function removeDraftKey(storage, localId) {
  if (!storage) return;
  try {
    storage.removeItem(storageKey(localId));
  } catch {
    // Ignore storage removal errors.
  }
}

function normalizeDeck(deck, fallbackId) {
  const now = new Date().toISOString();
  return {
    id: deck?.id || fallbackId,
    rev: Number.isFinite(Number(deck?.rev)) ? Math.trunc(Number(deck.rev)) : 0,
    game: String(deck?.game || 'pokemon'),
    name: String(deck?.name || 'Untitled deck').slice(0, 60),
    format: String(deck?.format || ''),
    note: String(deck?.note || '').slice(0, 4000),
    cover: deck?.cover || null,
    items: Array.isArray(deck?.items) ? clone(deck.items) : [],
    shareId: deck?.shareId || null,
    createdAt: deck?.createdAt || now,
    updatedAt: deck?.updatedAt || now,
  };
}

async function mapWithLimit(items, limit, worker) {
  const results = new Array(items.length);
  let cursor = 0;
  async function runOne() {
    while (cursor < items.length) {
      const idx = cursor;
      cursor += 1;
      results[idx] = await worker(items[idx], idx);
    }
  }
  const runners = [];
  const count = Math.min(Math.max(1, limit), items.length);
  for (let i = 0; i < count; i += 1) runners.push(runOne());
  await Promise.all(runners);
  return results;
}

export function createDeckStore({
  api = null,
  storage = defaultStorage(),
  eventTarget = defaultEventTarget(),
  debounceMs = DEFAULT_DEBOUNCE_MS,
  signedIn = false,
  uid = null,
  isOnline = () => (typeof navigator !== 'undefined' ? navigator.onLine !== false : true),
  now = () => new Date().toISOString(),
  idGen = defaultIdGen,
  setTimer = (fn, ms) => setTimeout(fn, ms),
  clearTimer = (id) => clearTimeout(id),
} = {}) {
  const drafts = readAllDrafts(storage);
  const listeners = new Set();
  const undoStacks = new Map();
  const redoStacks = new Map();
  const saveTimers = new Map();
  const inFlightSaves = new Map();

  let activeId = null;
  let userSignedIn = Boolean(signedIn);
  let currentUid = userSignedIn ? (uid ? String(uid) : null) : null;
  let storageState = 'ok';
  let status = isOnline() ? 'idle' : 'offline';
  let error = null;
  let syncing = false;

  function isVisibleDraft(draft) {
    if (!draft) return false;
    const owner = draft.owner ?? null;
    if (userSignedIn && currentUid) {
      return owner === currentUid || owner === null;
    }
    if (userSignedIn && !currentUid) {
      return owner === null;
    }
    return owner === null;
  }

  function findByAnyId(id) {
    if (!id) return null;
    const direct = drafts.get(id);
    if (direct && isVisibleDraft(direct)) return direct;
    for (const draft of drafts.values()) {
      if (!isVisibleDraft(draft)) continue;
      if (draft.serverId === id || draft.deck?.id === id) return draft;
    }
    return null;
  }

  function persist(draft) {
    if (!storage) {
      storageState = 'failed';
      return false;
    }
    try {
      storage.setItem(storageKey(draft.localId), JSON.stringify(draft));
      storageState = 'ok';
      return true;
    } catch {
      storageState = 'failed';
      if (!userSignedIn && status === 'saved') status = 'error';
      return false;
    }
  }

  function snapshot() {
    const list = [];
    let anyDirty = false;
    for (const d of drafts.values()) {
      if (!isVisibleDraft(d)) continue;
      if (d.dirty || d.pendingDelete) anyDirty = true;
      if (d.pendingDelete) continue;
      list.push({
        localId: d.localId,
        serverId: d.serverId || null,
        owner: d.owner ?? null,
        rev: d.rev || 0,
        dirty: Boolean(d.dirty),
        conflict: d.conflict ? clone(d.conflict) : null,
        deck: clone(d.deck),
      });
    }
    list.sort((a, b) => String(b.deck.updatedAt || '').localeCompare(String(a.deck.updatedAt || '')));
    const rawActive = activeId ? drafts.get(activeId) : null;
    const active = rawActive && isVisibleDraft(rawActive) ? rawActive : null;
    return {
      decks: list,
      activeId: active ? active.localId : null,
      activeDeck: active && !active.pendingDelete ? clone(active.deck) : null,
      activeConflict: active?.conflict ? clone(active.conflict) : null,
      dirty: anyDirty,
      canUndo: Boolean(active && (undoStacks.get(active.localId)?.length || 0) > 0),
      canRedo: Boolean(active && (redoStacks.get(active.localId)?.length || 0) > 0),
      status,
      storage: storageState,
      offline: !isOnline(),
      error,
      signedIn: userSignedIn,
      uid: currentUid,
      syncing,
    };
  }

  function emit() {
    const snap = snapshot();
    for (const fn of listeners) {
      try {
        fn(snap);
      } catch {
        // One failing subscriber must not break the store.
      }
    }
  }

  function subscribe(fn) {
    listeners.add(fn);
    return () => listeners.delete(fn);
  }

  function cancelTimer(localId) {
    const t = saveTimers.get(localId);
    if (t !== undefined) {
      clearTimer(t);
      saveTimers.delete(localId);
    }
  }

  function cancelAllTimers() {
    for (const id of [...saveTimers.keys()]) cancelTimer(id);
  }

  function scheduleSave(localId) {
    cancelTimer(localId);
    if (!api || !userSignedIn) return;
    if (!isOnline()) {
      status = 'offline';
      emit();
      return;
    }
    const t = setTimer(() => {
      saveTimers.delete(localId);
      saveDraftNow(localId).catch(() => {});
    }, debounceMs);
    saveTimers.set(localId, t);
  }

  function pushUndo(localId, prevDeck) {
    let stack = undoStacks.get(localId);
    if (!stack) {
      stack = [];
      undoStacks.set(localId, stack);
    }
    stack.push(clone(prevDeck));
    if (stack.length > MAX_HISTORY) stack.splice(0, stack.length - MAX_HISTORY);
    redoStacks.set(localId, []);
  }

  function removeLocalDraft(localId) {
    cancelTimer(localId);
    drafts.delete(localId);
    removeDraftKey(storage, localId);
    undoStacks.delete(localId);
    redoStacks.delete(localId);
    if (activeId === localId) activeId = null;
  }

  function createDraft(initial = {}) {
    const localId = idGen();
    const ts = now();
    const deck = normalizeDeck({
      ...initial,
      id: localId,
      rev: 0,
      createdAt: initial.createdAt || ts,
      updatedAt: ts,
    }, localId);
    const draft = {
      localId,
      serverId: null,
      owner: userSignedIn && currentUid ? currentUid : null,
      rev: 0,
      dirty: true,
      pendingDelete: false,
      editSeq: 1,
      updatedAt: ts,
      deck,
      conflict: null,
      lastSentRev: null,
    };
    drafts.set(localId, draft);
    activeId = localId;
    persist(draft);
    if (storageState === 'failed' && !userSignedIn) {
      status = 'error';
      error = 'Browser storage unavailable';
    }
    scheduleSave(localId);
    emit();
    return clone(deck);
  }

  function selectDeck(id) {
    const draft = findByAnyId(id);
    if (!draft || draft.pendingDelete) return null;
    activeId = draft.localId;
    emit();
    return clone(draft.deck);
  }

  function updateDeck(idOrPatch, maybePatch) {
    const hasId = typeof idOrPatch === 'string';
    const draft = hasId ? findByAnyId(idOrPatch) : (activeId ? findByAnyId(activeId) : null);
    const patch = hasId ? maybePatch : idOrPatch;
    if (!draft || draft.pendingDelete) return null;

    const prevDeck = clone(draft.deck);
    const nextDeck = typeof patch === 'function' ? patch(clone(draft.deck)) : { ...clone(draft.deck), ...patch };
    const ts = now();
    const normalized = normalizeDeck({
      ...nextDeck,
      id: draft.serverId || draft.localId,
      rev: draft.rev,
      createdAt: prevDeck.createdAt,
      updatedAt: ts,
    }, draft.localId);

    pushUndo(draft.localId, prevDeck);
    draft.deck = normalized;
    draft.dirty = true;
    draft.editSeq = (draft.editSeq || 0) + 1;
    draft.updatedAt = ts;
    persist(draft);
    if (storageState === 'failed' && !userSignedIn) {
      status = 'error';
      error = 'Browser storage unavailable';
    }
    scheduleSave(draft.localId);
    emit();
    return clone(draft.deck);
  }

  function undo(id = activeId) {
    const draft = findByAnyId(id);
    if (!draft) return null;
    const stack = undoStacks.get(draft.localId);
    if (!stack || !stack.length) return null;
    const prev = stack.pop();
    let redo = redoStacks.get(draft.localId);
    if (!redo) {
      redo = [];
      redoStacks.set(draft.localId, redo);
    }
    redo.push(clone(draft.deck));
    if (redo.length > MAX_HISTORY) redo.splice(0, redo.length - MAX_HISTORY);

    const ts = now();
    draft.deck = normalizeDeck({ ...prev, id: draft.serverId || draft.localId, rev: draft.rev, updatedAt: ts }, draft.localId);
    draft.dirty = true;
    draft.editSeq = (draft.editSeq || 0) + 1;
    draft.updatedAt = ts;
    persist(draft);
    scheduleSave(draft.localId);
    emit();
    return clone(draft.deck);
  }

  function redo(id = activeId) {
    const draft = findByAnyId(id);
    if (!draft) return null;
    const stack = redoStacks.get(draft.localId);
    if (!stack || !stack.length) return null;
    const next = stack.pop();
    let undoList = undoStacks.get(draft.localId);
    if (!undoList) {
      undoList = [];
      undoStacks.set(draft.localId, undoList);
    }
    undoList.push(clone(draft.deck));
    if (undoList.length > MAX_HISTORY) undoList.splice(0, undoList.length - MAX_HISTORY);

    const ts = now();
    draft.deck = normalizeDeck({ ...next, id: draft.serverId || draft.localId, rev: draft.rev, updatedAt: ts }, draft.localId);
    draft.dirty = true;
    draft.editSeq = (draft.editSeq || 0) + 1;
    draft.updatedAt = ts;
    persist(draft);
    scheduleSave(draft.localId);
    emit();
    return clone(draft.deck);
  }

  async function fetchRemoteDeck(serverId) {
    if (!serverId || !api || typeof api.get !== 'function') return null;
    try {
      const loaded = await api.get(serverId);
      return loaded?.deck || loaded || null;
    } catch {
      return null;
    }
  }

  async function saveDraftNow(id, { allowLostCreateRetry = true } = {}) {
    const draft = findByAnyId(id);
    if (!draft || !api || !userSignedIn) return null;
    if (draft.pendingDelete) return deleteDraftNow(draft.localId);
    if (draft.conflict) return null;
    if (!draft.dirty) return clone(draft.deck);

    if (inFlightSaves.has(draft.localId)) {
      return inFlightSaves.get(draft.localId);
    }

    if (!isOnline()) {
      status = 'offline';
      error = null;
      emit();
      return null;
    }

    const wasCreate = !draft.serverId;
    const sentSeq = draft.editSeq || 0;
    const sentRev = draft.rev;
    const payloadDeck = clone(draft.deck);
    const req = { deck: payloadDeck };
    if (draft.serverId) {
      req.id = draft.serverId;
      req.rev = draft.rev;
      draft.lastSentRev = draft.rev;
    } else {
      req.key = draft.localId;
      draft.lastSentRev = null;
    }

    status = 'saving';
    error = null;
    emit();

    const promise = (async () => {
      try {
        const res = await api.save(req);
        const saved = res?.deck || res;
        if (!saved || !saved.id) {
          throw new Error('Invalid save response');
        }
        draft.serverId = saved.id;
        draft.rev = Number.isFinite(Number(saved.rev)) ? Math.trunc(Number(saved.rev)) : (draft.rev + 1);
        draft.conflict = null;
        draft.lastSentRev = null;

        if ((draft.editSeq || 0) === sentSeq) {
          draft.deck = normalizeDeck({ ...draft.deck, ...saved, items: draft.deck.items }, draft.localId);
          draft.dirty = false;
          status = 'saved';
          persist(draft);
        } else {
          draft.deck.id = saved.id;
          draft.deck.rev = draft.rev;
          draft.dirty = true;
          persist(draft);
          scheduleSave(draft.localId);
        }
        error = null;
        emit();
        return clone(draft.deck);
      } catch (err) {
        if (isConflictError(err)) {
          let remote = err.deck || err.remote || err.body?.deck || null;
          if (!remote) {
            const lookupId = draft.serverId || err.id || err.body?.id;
            if (lookupId) remote = await fetchRemoteDeck(lookupId);
          }

          // Recover silently when a repeated first save (same key) hits rev 1 from a lost response.
          if (wasCreate && allowLostCreateRetry && remote && remote.id && Number(remote.rev) === 1) {
            draft.serverId = remote.id;
            draft.rev = 1;
            draft.deck.id = remote.id;
            draft.deck.rev = 1;
            draft.conflict = null;
            draft.dirty = true;
            persist(draft);
            inFlightSaves.delete(draft.localId);
            return saveDraftNow(draft.localId, { allowLostCreateRetry: false });
          }

          draft.conflict = {
            local: clone(draft.deck),
            remote: remote ? clone(remote) : null,
            staleRev: sentRev,
          };
          persist(draft);
          status = 'conflict';
          error = err.message || 'Deck changed elsewhere';
          emit();
          return null;
        }
        if (isNetworkError(err) || !isOnline()) {
          status = 'offline';
          error = err.message || 'Offline';
        } else {
          status = 'error';
          error = err.message || 'Save failed';
        }
        persist(draft);
        emit();
        return null;
      } finally {
        inFlightSaves.delete(draft.localId);
      }
    })();

    inFlightSaves.set(draft.localId, promise);
    return promise;
  }

  async function resolveConflict(id, choice) {
    const draft = findByAnyId(id);
    if (!draft || !draft.conflict) return null;
    let remote = draft.conflict.remote;
    const staleRev = draft.conflict.staleRev;

    if (choice === 'take_saved') {
      if (!remote && draft.serverId) {
        remote = await fetchRemoteDeck(draft.serverId);
      }
      if (!remote) return null;
      draft.serverId = remote.id || draft.serverId;
      draft.rev = Number.isFinite(Number(remote.rev)) ? Math.trunc(Number(remote.rev)) : draft.rev;
      draft.deck = normalizeDeck(remote, draft.localId);
      draft.dirty = false;
      draft.conflict = null;
      draft.lastSentRev = null;
      draft.editSeq = (draft.editSeq || 0) + 1;
      persist(draft);
      undoStacks.set(draft.localId, []);
      redoStacks.set(draft.localId, []);
      status = 'saved';
      error = null;
      emit();
      return clone(draft.deck);
    }

    if (choice === 'keep_mine') {
      if (!remote && draft.serverId) {
        remote = await fetchRemoteDeck(draft.serverId);
      }
      const nextRev = remote && Number.isFinite(Number(remote.rev)) ? Math.trunc(Number(remote.rev)) : null;
      // Never resend the old rev that already conflicted.
      if (nextRev === null || (staleRev !== null && staleRev !== undefined && nextRev === staleRev)) {
        status = 'error';
        error = 'Could not load newer saved deck';
        emit();
        return null;
      }
      draft.serverId = remote.id || draft.serverId;
      draft.rev = nextRev;
      draft.deck.id = draft.serverId;
      draft.deck.rev = nextRev;
      draft.conflict = null;
      draft.dirty = true;
      draft.editSeq = (draft.editSeq || 0) + 1;
      persist(draft);
      emit();
      return saveDraftNow(draft.localId);
    }

    return null;
  }

  async function deleteDraftNow(id) {
    const draft = findByAnyId(id);
    if (!draft) return true;
    cancelTimer(draft.localId);

    if (!draft.serverId || !api || !userSignedIn) {
      removeLocalDraft(draft.localId);
      emit();
      return true;
    }

    draft.pendingDelete = true;
    persist(draft);
    if (activeId === draft.localId) activeId = null;
    emit();

    if (!isOnline()) {
      status = 'offline';
      emit();
      return false;
    }

    try {
      await api.remove({ id: draft.serverId });
      removeLocalDraft(draft.localId);
      status = 'saved';
      error = null;
      emit();
      return true;
    } catch (err) {
      status = isNetworkError(err) || !isOnline() ? 'offline' : 'error';
      error = err.message || 'Delete failed';
      emit();
      return false;
    }
  }

  async function shareDeck(id, shared) {
    const draft = findByAnyId(id);
    if (!draft || !api || !userSignedIn) return null;
    if (draft.dirty || !draft.serverId) {
      await saveDraftNow(draft.localId);
    }
    if (!draft.serverId) return null;
    const res = await api.share({ id: draft.serverId, shared: Boolean(shared) });
    const updated = res?.deck || res;
    if (updated) {
      draft.rev = Number.isFinite(Number(updated.rev)) ? Math.trunc(Number(updated.rev)) : draft.rev;
      draft.deck.shareId = updated.shareId ?? null;
      draft.deck.rev = draft.rev;
      persist(draft);
      emit();
    }
    return clone(draft.deck);
  }

  async function flush() {
    cancelAllTimers();
    const pending = [...drafts.values()].filter((d) => isVisibleDraft(d) && (d.dirty || d.pendingDelete));
    for (const draft of pending) {
      if (draft.pendingDelete) await deleteDraftNow(draft.localId);
      else await saveDraftNow(draft.localId);
    }
  }

  /**
   * Hand over ownerless device decks to the signed-in uid, push dirty drafts,
   * remove clean vanished decks, re-create dirty vanished decks, and reload
   * changed or missing server decks with concurrency capped at 4.
   */
  async function syncOnSignIn(nextUid) {
    if (nextUid !== undefined) {
      currentUid = nextUid ? String(nextUid) : null;
    }
    userSignedIn = true;

    // Claim ownerless device drafts immediately.
    for (const draft of drafts.values()) {
      if ((draft.owner ?? null) === null && currentUid) {
        draft.owner = currentUid;
        persist(draft);
      }
    }

    if (!api) {
      emit();
      return snapshot();
    }
    if (!isOnline()) {
      status = 'offline';
      emit();
      return snapshot();
    }

    syncing = true;
    emit();

    try {
      const listed = await api.list();
      const summaries = Array.isArray(listed?.decks) ? listed.decks : [];
      const remoteById = new Map();
      for (const s of summaries) {
        if (s?.id) remoteById.set(s.id, s);
      }

      const toReload = [];

      for (const draft of [...drafts.values()]) {
        if (!isVisibleDraft(draft)) continue;

        if (draft.pendingDelete) {
          await deleteDraftNow(draft.localId);
          continue;
        }

        if (draft.serverId) {
          const remote = remoteById.get(draft.serverId);
          if (!remote) {
            if (!draft.dirty) {
              removeLocalDraft(draft.localId);
              continue;
            }
            // Dirty draft whose server copy vanished: keep it and save as a new deck.
            draft.serverId = null;
            draft.rev = 0;
            draft.deck.id = draft.localId;
            draft.deck.rev = 0;
            draft.conflict = null;
            persist(draft);
          } else if (!draft.dirty && Number(remote.rev) > draft.rev) {
            toReload.push({ id: remote.id, draft });
            continue;
          }
        }

        if (draft.dirty) {
          await saveDraftNow(draft.localId);
        }
      }

      const localServerIds = new Set();
      for (const d of drafts.values()) {
        if (isVisibleDraft(d) && d.serverId) localServerIds.add(d.serverId);
      }

      const toFetchNew = [];
      for (const summary of summaries) {
        if (summary?.id && !localServerIds.has(summary.id)) {
          toFetchNew.push(summary.id);
        }
      }

      if (typeof api.get === 'function') {
        const tasks = [
          ...toReload.map((item) => ({ kind: 'reload', id: item.id, draft: item.draft })),
          ...toFetchNew.map((id) => ({ kind: 'new', id, draft: null })),
        ];

        await mapWithLimit(tasks, MAX_CONCURRENT_GETS, async (task) => {
          const loaded = await api.get(task.id);
          const full = loaded?.deck || loaded;
          if (!full || !full.id) return;
          if (task.kind === 'reload' && task.draft && !task.draft.dirty) {
            task.draft.rev = Number.isFinite(Number(full.rev)) ? Math.trunc(Number(full.rev)) : task.draft.rev;
            task.draft.deck = normalizeDeck(full, task.draft.localId);
            task.draft.updatedAt = full.updatedAt || now();
            persist(task.draft);
            undoStacks.set(task.draft.localId, []);
            redoStacks.set(task.draft.localId, []);
            return;
          }
          if (task.kind === 'new') {
            const draft = {
              localId: full.id,
              serverId: full.id,
              owner: currentUid,
              rev: Number.isFinite(Number(full.rev)) ? Math.trunc(Number(full.rev)) : 0,
              dirty: false,
              pendingDelete: false,
              editSeq: 0,
              updatedAt: full.updatedAt || now(),
              deck: normalizeDeck(full, full.id),
              conflict: null,
              lastSentRev: null,
            };
            drafts.set(draft.localId, draft);
            persist(draft);
          }
        });
      }

      if (status !== 'conflict' && status !== 'error' && status !== 'offline') {
        status = 'saved';
      }
      error = null;
    } catch (err) {
      status = isNetworkError(err) || !isOnline() ? 'offline' : 'error';
      error = err.message || 'Sync failed';
    } finally {
      syncing = false;
      emit();
    }
    return snapshot();
  }

  function setSignedIn(next, nextUid = null) {
    if (!next) {
      cancelAllTimers();
      userSignedIn = false;
      currentUid = null;
      const active = activeId ? drafts.get(activeId) : null;
      if (active && (active.owner ?? null) !== null) activeId = null;
      error = null;
      status = isOnline() ? 'idle' : 'offline';
      emit();
      return Promise.resolve(snapshot());
    }
    userSignedIn = true;
    currentUid = nextUid ? String(nextUid) : null;
    return syncOnSignIn(currentUid);
  }

  function handleStorageEvent(event) {
    const key = event?.key;
    if (!key || !key.startsWith(DRAFT_PREFIX)) return;
    const localId = key.slice(DRAFT_PREFIX.length);
    const existing = drafts.get(localId);
    // Signed out, the browser's storage is the only copy and every change is in it at once, so the newest one counts. In an
    // account, an unsaved change waits for its own save, and the server tells two tabs apart.
    const shared = !userSignedIn && storageState === 'ok' && !existing?.owner;
    if (existing && !shared && (existing.dirty || existing.pendingDelete)) return;

    if (event.newValue === null || event.newValue === undefined) {
      if (existing) {
        drafts.delete(localId);
        undoStacks.delete(localId);
        redoStacks.delete(localId);
        if (activeId === localId) activeId = null;
        emit();
      }
      return;
    }

    try {
      const parsed = JSON.parse(event.newValue);
      if (!parsed || !parsed.localId) return;
      if (parsed.owner === undefined) parsed.owner = null;
      if (existing?.dirty && String(parsed.updatedAt) < String(existing.updatedAt)) return;
      drafts.set(parsed.localId, parsed);
      undoStacks.set(parsed.localId, []);
      redoStacks.set(parsed.localId, []);
      if (isVisibleDraft(parsed)) emit();
    } catch {
      // Ignore malformed cross-tab payload.
    }
  }

  const onStorage = (event) => handleStorageEvent(event);
  if (eventTarget && typeof eventTarget.addEventListener === 'function') {
    eventTarget.addEventListener('storage', onStorage);
  }

  function handleOnline() {
    if (status === 'offline') status = 'idle';
    emit();
    if (userSignedIn && api) return flush();
    return Promise.resolve();
  }

  function dispose() {
    cancelAllTimers();
    if (eventTarget && typeof eventTarget.removeEventListener === 'function') {
      eventTarget.removeEventListener('storage', onStorage);
    }
    listeners.clear();
  }

  return {
    subscribe,
    getState: snapshot,
    createDeck: createDraft,
    selectDeck,
    updateDeck,
    deleteDeck: deleteDraftNow,
    shareDeck,
    undo,
    redo,
    flush,
    saveNow: saveDraftNow,
    resolveConflict,
    syncOnSignIn,
    setSignedIn,
    handleOnline,
    handleStorageEvent,
    dispose,
  };
}
