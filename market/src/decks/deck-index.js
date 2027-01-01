/**
 * Client-side deck card catalog loader and fast in-browser search index.
 * Loads `/api/deck-cards?game=` once per game (memory -> Cache Storage by
 * version -> network) and searches 30,000+ cards well under a 16 ms frame.
 */

import { sectionFor } from './deck-rules.js';

const CACHE_NAME = 'pokoin-deck-cards-v1';
const memoryCache = new Map();
const inFlight = new Map();

const DIACRITICS_RE = /[\u0300-\u036f]/g;
const PUNCT_RE = /[^a-z0-9]+/g;
const EDGE_SPACE_RE = /^ +| +$/g;

export function foldText(value) {
  if (value === null || value === undefined) return '';
  return String(value)
    .normalize('NFD')
    .replace(DIACRITICS_RE, '')
    .toLowerCase()
    .replace(PUNCT_RE, ' ')
    .replace(EDGE_SPACE_RE, '');
}

function compactText(folded) {
  return folded.replace(/ +/g, '');
}

function toLowerSet(raw) {
  if (!raw) return null;
  if (raw instanceof Set) {
    if (!raw.size) return null;
    const out = new Set();
    for (const v of raw) {
      const s = String(v).trim().toLowerCase();
      if (s) out.add(s);
    }
    return out.size ? out : null;
  }
  const list = Array.isArray(raw) ? raw : [raw];
  const out = new Set();
  for (const v of list) {
    const s = String(v).trim().toLowerCase();
    if (s) out.add(s);
  }
  return out.size ? out : null;
}

function parseCostFilter(raw) {
  if (raw === null || raw === undefined || raw === '') return null;
  const list = Array.isArray(raw) ? raw : (raw instanceof Set ? [...raw] : [raw]);
  if (!list.length) return null;
  let mask = 0;
  let plusSeven = false;
  for (const item of list) {
    const s = String(item).trim();
    if (!s) continue;
    if (s === '7+' || s.endsWith('+')) {
      const min = Number.parseInt(s, 10);
      if (Number.isFinite(min) && min >= 7) {
        plusSeven = true;
      } else if (Number.isFinite(min)) {
        for (let i = Math.max(0, min); i <= 6; i += 1) mask |= (1 << i);
        plusSeven = true;
      }
      continue;
    }
    const n = Number.parseInt(s, 10);
    if (!Number.isFinite(n) || n < 0) continue;
    if (n >= 7) plusSeven = true;
    else mask |= (1 << n);
  }
  if (!mask && !plusSeven) return null;
  return { mask, plusSeven };
}

function ingestOwned(target, container) {
  if (!container) return;
  if (container instanceof Map) {
    for (const [k, v] of container.entries()) {
      if ((Number(v) || 0) > 0) target.add(String(k));
    }
  } else if (container instanceof Set) {
    for (const k of container) target.add(String(k));
  } else if (Array.isArray(container)) {
    for (const k of container) {
      if (k && typeof k === 'object') {
        const id = k.cardId ?? k.card_id ?? k.id;
        const qty = k.count ?? k.qty ?? 1;
        if (id != null && (Number(qty) || 0) > 0) target.add(String(id));
      } else if (k != null) {
        target.add(String(k));
      }
    }
  } else if (typeof container === 'object') {
    for (const [k, v] of Object.entries(container)) {
      if ((Number(v) || 0) > 0) target.add(String(k));
    }
  }
}

/**
 * Prepare a reusable owned-card matcher so repeated searches do not rebuild Sets.
 */
export function prepareOwned(ownedCounts, ownedKeys = null) {
  const idSet = new Set();
  const keySet = new Set();
  ingestOwned(idSet, ownedCounts);
  ingestOwned(keySet, ownedKeys);
  const matcher = (entry) => {
    if (!idSet.size && !keySet.size) return false;
    if (keySet.has(entry.card.key)) return true;
    if (idSet.has(entry.cardIdStr)) return true;
    const pids = entry.printingIds;
    for (let i = 0; i < pids.length; i += 1) {
      if (idSet.has(pids[i])) return true;
    }
    return false;
  };
  matcher._preparedOwned = true;
  matcher.size = idSet.size + keySet.size;
  return matcher;
}

function normalizeOwnedMatcher(owned, ownedIds, ownedKeys) {
  if (typeof owned === 'function' && owned._preparedOwned) return owned;
  if (!owned && !ownedIds && !ownedKeys) return null;
  const source = (owned && typeof owned === 'object') ? owned : null;
  return prepareOwned(ownedIds || source, ownedKeys);
}

function rowToCard(row, fieldIndex) {
  if (!Array.isArray(row)) return row;
  const key = row[fieldIndex.key] ?? '';
  const name = row[fieldIndex.name] ?? '';
  const kind = row[fieldIndex.kind] ?? '';
  const cost = row[fieldIndex.cost] ?? null;
  const colors = Array.isArray(row[fieldIndex.colors]) ? row[fieldIndex.colors] : [];
  const stats = (row[fieldIndex.stats] && typeof row[fieldIndex.stats] === 'object') ? row[fieldIndex.stats] : {};
  const cardId = row[fieldIndex.cardId] != null ? String(row[fieldIndex.cardId]) : '';
  const number = row[fieldIndex.number] ?? '';
  const set = row[fieldIndex.set] ?? '';
  const image = row[fieldIndex.image] ?? '';
  const printings = Array.isArray(row[fieldIndex.printings]) ? row[fieldIndex.printings] : [];
  return { key, name, kind, cost, colors, stats, cardId, number, set, image, printings };
}

function defaultFieldIndex(fields) {
  const names = Array.isArray(fields) && fields.length
    ? fields
    : ['key', 'name', 'kind', 'cost', 'colors', 'stats', 'cardId', 'number', 'set', 'image', 'printings'];
  const idx = {};
  for (let i = 0; i < names.length; i += 1) idx[names[i]] = i;
  return idx;
}

/**
 * Build a searchable index from a `/api/deck-cards` payload.
 */
export function buildDeckIndex(payload) {
  const game = String(payload?.game || '');
  const version = String(payload?.version || '');
  const rawCards = Array.isArray(payload?.cards) ? payload.cards : [];
  const fieldIndex = defaultFieldIndex(payload?.fields);

  const cards = new Array(rawCards.length);
  const entries = new Array(rawCards.length);
  const byKey = new Map();
  const byCardId = new Map();
  const kindSet = new Set();
  const colourSet = new Set();
  const sectionCache = new Map();

  for (let i = 0; i < rawCards.length; i += 1) {
    const card = rowToCard(rawCards[i], fieldIndex);
    cards[i] = card;
    if (card.key) byKey.set(card.key, card);
    const cardIdStr = card.cardId != null ? String(card.cardId) : '';
    if (cardIdStr) byCardId.set(cardIdStr, card);

    const printingIds = [];
    if (Array.isArray(card.printings)) {
      for (let p = 0; p < card.printings.length; p += 1) {
        const pr = card.printings[p];
        const pid = Array.isArray(pr) ? (pr[0] != null ? String(pr[0]) : '') : (pr?.cardId != null ? String(pr.cardId) : '');
        if (pid) {
          printingIds.push(pid);
          if (!byCardId.has(pid)) byCardId.set(pid, card);
        }
      }
    }

    const kindLower = String(card.kind || '').trim().toLowerCase();
    if (kindLower) kindSet.add(kindLower);
    const lineLower = String(card.stats?.line || '').trim().toLowerCase();

    const rawColours = Array.isArray(card.colors) ? card.colors : (Array.isArray(card.colours) ? card.colours : []);
    const coloursLower = new Array(rawColours.length);
    for (let c = 0; c < rawColours.length; c += 1) {
      const col = String(rawColours[c] || '').trim();
      if (col) colourSet.add(col);
      coloursLower[c] = col.toLowerCase();
    }

    const numRaw = card.cost;
    const costNum = (numRaw === null || numRaw === undefined || numRaw === '') ? NaN : Number(numRaw);

    const foldedName = foldText(card.name);
    const foldedNumber = foldText(card.number);
    const compactNumber = compactText(foldedNumber);
    const foldedSet = foldText(card.set);
    // Leading space before every field lets word-start matching use indexOf(' ' + token).
    const haystack = ` ${foldedName} ${foldedNumber} ${compactNumber} ${foldedSet}`;

    entries[i] = {
      card,
      cardIdStr,
      printingIds,
      kindLower,
      lineLower,
      coloursLower,
      costNum,
      foldedName,
      foldedNumber,
      compactNumber,
      foldedSet,
      haystack,
      ownedCount: 0,
    };
  }

  // Pre-sort by folded name so default browsing and tie-breaks are stable and cheap.
  entries.sort((a, b) => (a.foldedName < b.foldedName ? -1 : (a.foldedName > b.foldedName ? 1 : 0)));

  function getSectionForEntry(entry, formatKey) {
    let map = sectionCache.get(formatKey);
    if (!map) {
      map = new WeakMap();
      sectionCache.set(formatKey, map);
    }
    let sec = map.get(entry);
    if (sec === undefined) {
      sec = sectionFor(entry.card, formatKey);
      map.set(entry, sec);
    }
    return sec;
  }

  function search(query = '', filters = null, sort = 'name') {
    const foldedQuery = foldText(query);
    const hasQuery = foldedQuery.length > 0;
    const tokens = hasQuery ? foldedQuery.split(' ').map((t) => ` ${t}`) : null;
    const tokenCount = tokens ? tokens.length : 0;
    const firstToken = tokenCount > 0 ? tokens[0] : '';
    const qCompact = hasQuery ? compactText(foldedQuery) : '';

    const kinds = filters ? toLowerSet(filters.kinds) : null;
    const lineFilter = filters?.line ? String(filters.line).trim().toLowerCase() : '';
    const colours = filters ? toLowerSet(filters.colours ?? filters.colors) : null;
    const colorMode = filters?.colorMode || 'any';
    const costFilter = filters ? parseCostFilter(filters.cost) : null;
    const sectionFilter = filters?.section ? String(filters.section).trim().toLowerCase() : '';
    const formatRef = filters?.format || game || 'free';
    const ownedMatcher = filters
      ? normalizeOwnedMatcher(filters.owned, filters.ownedIds, filters.ownedKeys)
      : null;

    const results = [];
    const tiers = hasQuery ? [] : null;
    const len = entries.length;

    for (let i = 0; i < len; i += 1) {
      const e = entries[i];

      if (lineFilter && e.lineLower !== lineFilter) continue;

      if (kinds && !kinds.has(e.kindLower)) continue;

      if (colours) {
        const cols = e.coloursLower;
        if (colorMode === 'within') {
          let ok = true;
          for (let c = 0; c < cols.length; c += 1) {
            if (!colours.has(cols[c])) { ok = false; break; }
          }
          if (!ok) continue;
        } else if (colorMode === 'all') {
          let matched = 0;
          for (const target of colours) {
            if (cols.indexOf(target) !== -1) matched += 1;
          }
          if (matched !== colours.size) continue;
        } else {
          let hit = false;
          for (let c = 0; c < cols.length; c += 1) {
            if (colours.has(cols[c])) { hit = true; break; }
          }
          if (!hit) continue;
        }
      }

      if (costFilter) {
        const c = e.costNum;
        if (Number.isNaN(c)) continue;
        const ci = Math.trunc(c);
        if (ci >= 7) {
          if (!costFilter.plusSeven) continue;
        } else if (ci >= 0) {
          if ((costFilter.mask & (1 << ci)) === 0) continue;
        } else {
          continue;
        }
      }

      if (sectionFilter) {
        const sec = e.card.section ? String(e.card.section).toLowerCase() : getSectionForEntry(e, formatRef);
        if (sec !== sectionFilter) continue;
      }

      if (ownedMatcher && !ownedMatcher(e)) continue;

      if (hasQuery) {
        const h = e.haystack;
        if (h.indexOf(firstToken) === -1) continue;
        let match = true;
        for (let t = 1; t < tokenCount; t += 1) {
          if (h.indexOf(tokens[t]) === -1) { match = false; break; }
        }
        if (!match) continue;

        let tier = 2;
        if (e.foldedNumber === foldedQuery || (qCompact && e.compactNumber === qCompact)) {
          tier = 0;
        } else if (e.foldedName.startsWith(foldedQuery)) {
          tier = 1;
        }
        tiers.push(tier);
      }

      results.push(e);
    }

    const needSort = hasQuery || (sort && sort !== 'name');
    if (needSort && results.length > 1) {
      const sortKey = sort || 'name';
      const order = new Array(results.length);
      for (let i = 0; i < results.length; i += 1) order[i] = i;

      order.sort((ai, bi) => {
        if (hasQuery) {
          const dt = tiers[ai] - tiers[bi];
          if (dt !== 0) return dt;
        }
        const a = results[ai];
        const b = results[bi];
        switch (sortKey) {
          case 'cost': {
            const ac = Number.isNaN(a.costNum) ? Number.POSITIVE_INFINITY : a.costNum;
            const bc = Number.isNaN(b.costNum) ? Number.POSITIVE_INFINITY : b.costNum;
            if (ac !== bc) return ac - bc;
            break;
          }
          case 'cost-desc': {
            const ac = Number.isNaN(a.costNum) ? Number.NEGATIVE_INFINITY : a.costNum;
            const bc = Number.isNaN(b.costNum) ? Number.NEGATIVE_INFINITY : b.costNum;
            if (ac !== bc) return bc - ac;
            break;
          }
          case 'number':
            if (a.foldedNumber < b.foldedNumber) return -1;
            if (a.foldedNumber > b.foldedNumber) return 1;
            break;
          case 'set':
            if (a.foldedSet < b.foldedSet) return -1;
            if (a.foldedSet > b.foldedSet) return 1;
            break;
          default:
            break;
        }
        if (a.foldedName < b.foldedName) return -1;
        if (a.foldedName > b.foldedName) return 1;
        return 0;
      });

      const out = new Array(results.length);
      for (let i = 0; i < order.length; i += 1) out[i] = results[order[i]].card;
      return out;
    }

    const out = new Array(results.length);
    for (let i = 0; i < results.length; i += 1) out[i] = results[i].card;
    return out;
  }

  return {
    game,
    version,
    count: cards.length,
    cards,
    byKey,
    byCardId,
    facets: {
      kinds: [...kindSet].sort(),
      colours: [...colourSet].sort(),
    },
    search,
  };
}

function cacheUrlFor(baseUrl, game, version) {
  const sep = baseUrl.includes('?') ? '&' : '?';
  const base = `${baseUrl}${sep}game=${encodeURIComponent(game)}`;
  return version ? `${base}&v=${encodeURIComponent(version)}` : base;
}

async function readFromCacheStorage(cachesApi, baseUrl, game, expectedVersion) {
  if (!cachesApi || typeof cachesApi.open !== 'function') return null;
  try {
    const cache = await cachesApi.open(CACHE_NAME);
    const latest = await cache.match(cacheUrlFor(baseUrl, game, ''));
    if (latest) {
      const payload = await latest.json();
      if (!expectedVersion || !payload?.version || payload.version === expectedVersion) {
        return payload;
      }
      return null;
    }
    if (expectedVersion) {
      const hit = await cache.match(cacheUrlFor(baseUrl, game, expectedVersion));
      if (hit) return hit.json();
    }
    return null;
  } catch {
    return null;
  }
}

async function writeToCacheStorage(cachesApi, baseUrl, game, payload) {
  if (!cachesApi || typeof cachesApi.open !== 'function' || typeof Response === 'undefined') return;
  try {
    const cache = await cachesApi.open(CACHE_NAME);
    const canonical = cacheUrlFor(baseUrl, game, '');
    // Keep only the newest list per game in Cache Storage.
    if (typeof cache.keys === 'function' && typeof cache.delete === 'function') {
      const prefix = `${canonical}&v=`;
      const keys = await cache.keys();
      for (const req of keys) {
        const url = typeof req === 'string' ? req : req?.url;
        if (url && url.startsWith(prefix)) await cache.delete(req);
      }
    }
    const body = JSON.stringify(payload);
    const headers = { 'content-type': 'application/json' };
    await cache.put(canonical, new Response(body, { headers }));
  } catch {
    // Cache Storage is best-effort (private mode, quota, tests without Response).
  }
}

function revalidateInBackground({ fetchFn, cachesApi, baseUrl, gameId, storedVersion, useMemory, onUpdate }) {
  if (!fetchFn) return;
  const url = cacheUrlFor(baseUrl, gameId, '');
  Promise.resolve()
    .then(() => fetchFn(url, { headers: { accept: 'application/json' } }))
    .then(async (res) => {
      if (!res || !res.ok) return;
      const payload = await res.json();
      if (!payload || !Array.isArray(payload.cards)) return;
      const nextVersion = String(payload.version || '');
      if (nextVersion && nextVersion === storedVersion) return;
      const idx = buildDeckIndex(payload);
      if (useMemory) memoryCache.set(gameId, idx);
      await writeToCacheStorage(cachesApi, baseUrl, gameId, payload);
      if (typeof onUpdate === 'function') onUpdate(idx);
    })
    .catch(() => {
      // Offline or failed background check keeps the stored list working.
    });
}

/**
 * Load and index `/api/deck-cards?game=<id>` once per game:
 * memory -> browser Cache Storage (with background revalidation) -> network.
 */
export async function loadDeckCards(game, opts = {}) {
  const gameId = String(game || '').trim().toLowerCase();
  if (!gameId) throw new Error('Game id required');

  const expectedVersion = opts.version ? String(opts.version) : '';
  const baseUrl = opts.baseUrl || '/api/deck-cards';
  const fetchFn = opts.fetchFn || (typeof fetch === 'function' ? fetch : null);
  const cachesApi = opts.cachesApi !== undefined
    ? opts.cachesApi
    : (typeof caches !== 'undefined' ? caches : null);
  const useMemory = opts.useMemory !== false;
  const revalidate = opts.revalidate !== false;
  const onUpdate = typeof opts.onUpdate === 'function' ? opts.onUpdate : null;

  if (useMemory && memoryCache.has(gameId)) {
    const cached = memoryCache.get(gameId);
    if (!expectedVersion || cached.version === expectedVersion) return cached;
  }

  const flightKey = `${gameId}::${expectedVersion}`;
  if (useMemory && inFlight.has(flightKey)) {
    return inFlight.get(flightKey);
  }

  const task = (async () => {
    const stored = await readFromCacheStorage(cachesApi, baseUrl, gameId, expectedVersion);
    if (stored && Array.isArray(stored.cards)) {
      const idx = buildDeckIndex(stored);
      if (useMemory) memoryCache.set(gameId, idx);
      if (revalidate && !expectedVersion) {
        revalidateInBackground({
          fetchFn,
          cachesApi,
          baseUrl,
          gameId,
          storedVersion: idx.version,
          useMemory,
          onUpdate,
        });
      }
      return idx;
    }

    if (!fetchFn) throw new Error('No fetch available to load deck cards');
    const url = cacheUrlFor(baseUrl, gameId, expectedVersion);
    const res = await fetchFn(url, { headers: { accept: 'application/json' } });
    if (!res || !res.ok) {
      throw new Error(`Failed to load deck cards for ${gameId} (${res?.status ?? 'network'})`);
    }
    const payload = await res.json();
    const idx = buildDeckIndex(payload);
    if (useMemory) memoryCache.set(gameId, idx);
    await writeToCacheStorage(cachesApi, baseUrl, gameId, payload);
    return idx;
  })();

  if (useMemory) inFlight.set(flightKey, task);
  try {
    return await task;
  } finally {
    if (useMemory) inFlight.delete(flightKey);
  }
}

export function clearDeckCardsCache(game) {
  if (game) {
    const id = String(game).trim().toLowerCase();
    memoryCache.delete(id);
    for (const k of inFlight.keys()) {
      if (k.startsWith(`${id}::`)) inFlight.delete(k);
    }
  } else {
    memoryCache.clear();
    inFlight.clear();
  }
}
