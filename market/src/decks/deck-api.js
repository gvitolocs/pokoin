/**
 * Small HTTP client wrapper for Piece B's `/api/marketplace-decks` routes.
 * Normalizes thrown errors so callers can inspect `err.status`, `err.code`, and `err.body`.
 */

const DECKS_API = '/api/marketplace-decks';

function normalizeApiError(err) {
  if (!err || typeof err !== 'object') {
    const out = new Error(String(err || 'Request failed'));
    out.status = 0;
    out.code = '';
    out.body = null;
    return out;
  }
  const body = err.body ?? null;
  if (err.code === undefined || err.code === '') {
    err.code = String(body?.error || body?.code || '');
  }
  if (err.body === undefined) err.body = body;
  return err;
}

async function wrap(promise) {
  try {
    return await promise;
  } catch (err) {
    throw normalizeApiError(err);
  }
}

export function deckApi({ getJson, postJson } = {}) {
  if (typeof getJson !== 'function' || typeof postJson !== 'function') {
    throw new Error('deckApi requires getJson and postJson');
  }

  return {
    list() {
      return wrap(getJson(DECKS_API));
    },
    get(id) {
      return wrap(getJson(`${DECKS_API}?id=${encodeURIComponent(String(id))}`));
    },
    save({ id, rev, key, deck } = {}) {
      const body = { deck };
      if (id !== undefined && id !== null && id !== '') {
        body.id = id;
        if (rev !== undefined && rev !== null) body.rev = rev;
      } else if (key !== undefined && key !== null && key !== '') {
        body.key = key;
      }
      return wrap(postJson(`${DECKS_API}?action=save`, body));
    },
    remove({ id } = {}) {
      return wrap(postJson(`${DECKS_API}?action=delete`, { id }));
    },
    share({ id, shared } = {}) {
      return wrap(postJson(`${DECKS_API}?action=share`, { id, shared: Boolean(shared) }));
    },
  };
}
