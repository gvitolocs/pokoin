/**
 * Seller inventory only surfaces listings that can still appear on a card desk.
 * Cancelled (inactive) and sold-out rows stay in Postgres for history but must
 * not look like live inventory links.
 */

import { game, gameIdFromPath, gamePublicPath, knownGameId, publicGamePath } from './game.js';
import { listingOrigin } from './inventory-origin.js';
import { stackPosToIndex } from './scan-model.js';
import {
  CONDITION_GRADES,
  matchesConditionFilter,
  normalizeConditionGrade,
  normalizeConditionSelection,
} from './condition-filter.js';
import {
  compareCollectorNumbers,
  compareLocationValues,
  comparePriceDiff,
  compareRarities,
  compareSetRelease,
} from './card-sort-fields.js';
import { naturalCmp } from './zero-sort.js';

export function isLiveInventoryListing(row) {
  if (!row || typeof row !== 'object') return false;
  const status = String(row.status || 'active').toLowerCase();
  if (status !== 'active' && status !== 'paused') return false;
  return Number(row.quantityAvailable ?? row.quantity_available ?? 0) > 0;
}

export function liveInventoryListings(rows) {
  return (Array.isArray(rows) ? rows : []).filter(isLiveInventoryListing);
}

/** Card count and summed asking PKN for live inventory rows only. */
export function summarizeLiveInventory(rows) {
  const live = liveInventoryListings(rows);
  let cards = 0;
  let listedPkn = 0;
  for (const row of live) {
    const qty = Math.max(0, Number(row.quantityAvailable ?? row.quantity_available ?? 0) || 0);
    const price = Math.max(0, Number(row.pricePkn ?? row.price_pkn ?? 0) || 0);
    cards += qty;
    listedPkn += price * qty;
  }
  return {
    listings: live.length,
    cards,
    listedPkn,
  };
}

/**
 * Card desk for a seller row. The API's canonical paths are game-less, and a
 * game-less desk URL opens the Pokémon catalog ("Card market not found." for a
 * Battle Spirits Saga card), so the path gets the slug of the row's own
 * `marketplaceGame`, else of `gameId` (the stock desk's selected game).
 */
export function inventoryListingHref(row, gameId = game().id) {
  const target = knownGameId(row?.marketplaceGame || row?.marketplace_game) || knownGameId(gameId) || 'pokemon';
  const path = String(row?.canonicalPath || row?.canonical_path || '').trim();
  if (gameIdFromPath(path)) return path;
  if (path.startsWith('/marketplace/')) return publicGamePath(path, target);
  const id = String(row?.cardId || row?.card_id || '').trim();
  if (/^\d+$/.test(id)) return publicGamePath(`/marketplace/en/cards/${id}`, target);
  return gamePublicPath(target);
}

export function inventoryListingMeta(row, formatPkn) {
  const price = typeof formatPkn === 'function'
    ? formatPkn(row?.pricePkn ?? row?.price_pkn)
    : `${row?.pricePkn ?? row?.price_pkn ?? 0} PKN`;
  const parts = [
    price,
    row?.condition || 'NM',
    `qty ${row?.quantityAvailable ?? row?.quantity_available ?? 1}`,
  ];
  const status = String(row?.status || '').toLowerCase();
  if (status === 'paused') parts.push('paused');
  const language = String(row?.language || '').trim().toUpperCase();
  if (language && language !== 'EN') parts.push(language);
  const loc = String(row?.location || '').trim();
  if (loc) parts.push(loc);
  return parts.join(' · ');
}

/** Short listed date for the inventory table (e.g. 30/09). */
export function inventoryRowDate(row) {
  const raw = String(row?.createdAt || row?.created_at || '').trim();
  const match = raw.match(/^(\d{4})-(\d{2})-(\d{2})/);
  if (!match) return '';
  return `${match[3]}/${match[2]}`;
}

/** Storage location string of a listing or holding row. */
export function rowLocationText(row) {
  return String(row?.location || row?.storageLocation || row?.storage_location || row?.slot || '').trim();
}

/** Fold case and slot separators (`·`, `-`, `_`, `/`, spaces) so `BOX-28` matches `BOX · 28`. */
export function normalizeLocationToken(value) {
  return String(value || '').toLowerCase().replace(/[\s·•.,_/\\-]+/g, '');
}

/** Parse a stack segment like `7` or `7-9` into an inclusive `[lo, hi]` range. */
function stackSpanOf(raw) {
  const sepIndex = String(raw || '').search(/[·•]/);
  if (sepIndex === -1) return null;
  const first = String(raw || '').slice(sepIndex + 1).split(/[·•]/)[0]?.trim() || '';
  const range = first.match(/^(\d+)\s*[-–—]\s*(\d+)$/);
  if (range) {
    const lo = parseInt(range[1], 10);
    const hi = parseInt(range[2], 10);
    if (Number.isFinite(lo) && Number.isFinite(hi) && lo > 0 && hi >= lo) return [lo, hi];
  }
  const single = parseInt(first, 10);
  return Number.isFinite(single) && single > 0 ? [single, single] : null;
}

/**
 * Split a `;`-separated location filter expression into `{ prefix, neg, token }`
 * for the trailing active clause so autocomplete can edit just the active clause.
 */
export function splitLocationClause(expr) {
  const raw = String(expr || '');
  const idx = raw.lastIndexOf(';');
  const prefix = idx === -1 ? '' : `${raw.slice(0, idx + 1)} `;
  const tail = (idx === -1 ? raw : raw.slice(idx + 1)).trimStart();
  const neg = tail.startsWith('!');
  const token = (neg ? tail.slice(1) : tail).trim();
  return { prefix, neg, token };
}

/**
 * Scan-Desk-consistent box suggestions for the MyPokoin Location combobox.
 * Matches only Box names (never dumping hundreds of individual card positions).
 */
export function locationBoxSuggestions(boxes, expr, limit = 16) {
  const list = Array.isArray(boxes) ? boxes : [];
  const { token } = splitLocationClause(expr);
  if (!token || token === '""' || token === "''") return list.slice(0, limit);
  const parsed = parseListingLocation(token);
  const q = (parsed.box || token).trim().toLowerCase();
  const qFold = normalizeLocationToken(q);
  if (!q) return list.slice(0, limit);
  return list
    .filter((entry) => {
      const name = String(entry?.name || '');
      const low = name.toLowerCase();
      return low.includes(q) || (qFold.length > 0 && normalizeLocationToken(name).includes(qFold));
    })
    .slice(0, limit);
}

function positionSpanOf(raw) {
  const parsed = parseListingLocation(raw);
  if (!parsed.structured) return null;
  const end = listingSlotEnd(raw);
  if (parsed.position != null) {
    const startPos = parsed.position;
    const endPos = end.stack === parsed.stack && end.position != null ? end.position : startPos;
    return [Math.min(startPos, endPos), Math.max(startPos, endPos)];
  }
  return null;
}

/**
 * PowerTools-style location filter: plain substring or separator-folded match
 * (`FUOCOBOME-28` matches `FUOCOBOME · 28`), exact stack match when using
 * `box·stack` (so `box·1` does not match `box·10·5`), `;` for OR clauses,
 * `!` prefix for exclusion, and `""` to find listings with no location set.
 */
export function matchesLocationFilter(row, expr) {
  const raw = String(expr || '').trim();
  if (!raw) return true;
  const loc = rowLocationText(row);
  const locLow = loc.toLowerCase();
  const locFold = normalizeLocationToken(loc);
  const clauses = raw.split(';').map((part) => part.trim()).filter(Boolean);
  if (!clauses.length) return true;
  return clauses.some((clause) => {
    if (clause === '""' || clause === "''") return !loc;
    const neg = clause.startsWith('!');
    const term = (neg ? clause.slice(1) : clause).trim();
    if (!term) return true;
    let hit = false;
    if (/[·•]/.test(term)) {
      const tp = parseListingLocation(term);
      const rp = parseListingLocation(loc);
      if (tp.box && tp.stack != null) {
        if (rp.box && rp.box.toLowerCase() === tp.box.toLowerCase()) {
          if (tp.position != null) {
            const pSpan = positionSpanOf(loc);
            hit = rp.stack === tp.stack && (
              (pSpan ? (tp.position >= pSpan[0] && tp.position <= pSpan[1]) : rp.position === tp.position)
              || locLow.includes(term.toLowerCase())
            );
          } else {
            const span = stackSpanOf(loc);
            hit = span ? (tp.stack >= span[0] && tp.stack <= span[1]) : rp.stack === tp.stack;
          }
        }
      } else {
        const termLow = term.toLowerCase();
        const termFold = normalizeLocationToken(term);
        hit = locLow.includes(termLow) || (termFold.length > 0 && locFold.includes(termFold));
      }
    } else {
      const termLow = term.toLowerCase();
      const termFold = normalizeLocationToken(term);
      hit = locLow.includes(termLow) || (termFold.length > 0 && locFold.includes(termFold));
    }
    return neg ? !hit : hit;
  });
}

/** Total asking value in PKN (`pricePkn * quantityAvailable`) across a set of listings. */
export function sumInventoryValuePkn(rows) {
  let total = 0;
  for (const row of (Array.isArray(rows) ? rows : [])) {
    const qty = Math.max(0, Number(row?.quantityAvailable ?? row?.quantity_available ?? row?.quantity ?? 0) || 0);
    const price = Number(row?.pricePkn ?? row?.price_pkn ?? 0) || 0;
    if (qty > 0 && price > 0) total += qty * price;
  }
  return total;
}

/** Row name searched case-insensitively across name, set, collector and location. */
function inventoryRowHaystack(row) {
  return [
    row?.cardName || row?.name,
    row?.setName || row?.set_name,
    row?.collectorNumber || row?.collector_number,
    rowLocationText(row),
  ]
    .map((part) => String(part || '').toLowerCase())
    .join(' ');
}

/**
 * PowerTools-style client filters: text query, dedicated location filter,
 * status, condition, language, origin (inventory-origin.js ids), and
 * `duplicatesOnly` with `duplicates` (the findCrossSourceDuplicates map, or a
 * Set of listing ids).
 */
export function rowMarketplaceGame(row) {
  return String(row?.marketplaceGame || row?.marketplace_game || row?.game || 'pokemon').trim().toLowerCase() || 'pokemon';
}

export function gamesOf(rows) {
  const counts = new Map();
  for (const row of Array.isArray(rows) ? rows : []) {
    const id = rowMarketplaceGame(row);
    counts.set(id, (counts.get(id) || 0) + 1);
  }
  return [...counts.entries()]
    .map(([id, count]) => ({ id, count }))
    .sort((a, b) => (b.count - a.count) || (a.id === 'pokemon' ? -1 : b.id === 'pokemon' ? 1 : a.id.localeCompare(b.id)));
}

export function filterInventoryRows(rows, {
  query = '', location = '', status = '', condition = '', conditions = null, language = '', origin = '', game = '', duplicatesOnly = false, duplicates = null,
} = {}) {
  const list = Array.isArray(rows) ? rows : [];
  const wantOrigin = String(origin || '').toLowerCase();
  const wantGame = String(game || '').trim().toLowerCase();
  const needle = String(query || '').trim().toLowerCase();
  const needleFold = normalizeLocationToken(needle);
  const wantStatus = String(status || '').toLowerCase();
  const wantCondition = String(condition || '').toUpperCase();
  const wantConditions = normalizeConditionSelection(conditions);
  const wantLanguage = String(language || '').toUpperCase();
  return list.filter((row) => {
    if (needle) {
      const hayHit = inventoryRowHaystack(row).includes(needle);
      const locHit = needleFold.length > 0 && normalizeLocationToken(rowLocationText(row)).includes(needleFold);
      if (!hayHit && !locHit) return false;
    }
    if (location && !matchesLocationFilter(row, location)) return false;
    if (wantStatus) {
      const rowStatus = String(row?.status || 'active').toLowerCase();
      if (rowStatus !== wantStatus) return false;
    }
    if (wantConditions.length) {
      if (!matchesConditionFilter(row, wantConditions)) return false;
    } else if (wantCondition) {
      const rowCondition = String(row?.condition || 'NM').toUpperCase();
      if (rowCondition !== wantCondition && normalizeConditionGrade(rowCondition) !== normalizeConditionGrade(wantCondition)) {
        return false;
      }
    }
    if (wantLanguage) {
      const rowLanguage = String(row?.language || '').toUpperCase();
      if (rowLanguage !== wantLanguage) return false;
    }
    if (wantOrigin && listingOrigin(row) !== wantOrigin) return false;
    if (wantGame && rowMarketplaceGame(row) !== wantGame) return false;
    if (duplicatesOnly && !duplicates?.has?.(String(row?.id ?? ''))) return false;
    return true;
  });
}

export const INVENTORY_SORTS = [
  'newest',
  'oldest',
  'name',
  'name-desc',
  'collector-up',
  'collector-down',
  'rarity-up',
  'rarity-down',
  'release-up',
  'release-down',
  'price-up',
  'price-down',
  'diff-up',
  'diff-down',
  'location-up',
  'location-down',
  'condition-up',
  'condition-down',
  'qty-down',
];

const CONDITION_ORDER = new Map(CONDITION_GRADES.map((grade, index) => [grade, index]));

/** Sort rows for the inventory table. */
export function sortInventoryRows(rows, sort = 'newest', { marketPriceOf = null } = {}) {
  const list = [...(Array.isArray(rows) ? rows : [])];
  const price = (row) => Number(row?.pricePkn ?? row?.price_pkn ?? 0) || 0;
  const qty = (row) => Number(row?.quantityAvailable ?? row?.quantity_available ?? 0) || 0;
  const created = (row) => String(row?.createdAt || row?.created_at || row?.listedAt || row?.listed_at || '');
  const name = (row) => String(row?.cardName || row?.name || '');
  const setName = (row) => String(row?.setName || row?.set_name || '');
  const collector = (row) => row?.collectorNumber ?? row?.collector_number ?? '';
  const condRank = (row) => {
    const grade = normalizeConditionGrade(row?.condition || 'NM') || 'NM';
    return CONDITION_ORDER.has(grade) ? CONDITION_ORDER.get(grade) : 99;
  };
  const mkt = typeof marketPriceOf === 'function' ? marketPriceOf : () => null;
  switch (sort) {
    case 'oldest':
      return list.sort((a, b) => created(a).localeCompare(created(b)));
    case 'price-up':
      return list.sort((a, b) => price(a) - price(b) || naturalCmp(name(a), name(b)));
    case 'price-down':
      return list.sort((a, b) => price(b) - price(a) || naturalCmp(name(a), name(b)));
    case 'qty-down':
      return list.sort((a, b) => qty(b) - qty(a) || naturalCmp(name(a), name(b)));
    case 'name':
      return list.sort((a, b) => naturalCmp(name(a), name(b)) || naturalCmp(setName(a), setName(b)));
    case 'name-desc':
      return list.sort((a, b) => naturalCmp(name(b), name(a)) || naturalCmp(setName(b), setName(a)));
    case 'collector-up':
      return list.sort((a, b) => compareCollectorNumbers(collector(a), collector(b), 'asc') || naturalCmp(setName(a), setName(b)) || naturalCmp(name(a), name(b)));
    case 'collector-down':
      return list.sort((a, b) => compareCollectorNumbers(collector(a), collector(b), 'desc') || naturalCmp(setName(a), setName(b)) || naturalCmp(name(a), name(b)));
    case 'rarity-up':
      return list.sort((a, b) => compareRarities(a, b, 'asc') || naturalCmp(name(a), name(b)));
    case 'rarity-down':
      return list.sort((a, b) => compareRarities(a, b, 'desc') || naturalCmp(name(a), name(b)));
    case 'release-up':
      return list.sort((a, b) => compareSetRelease(a, b, 'asc') || compareCollectorNumbers(collector(a), collector(b), 'asc') || naturalCmp(name(a), name(b)));
    case 'release-down':
      return list.sort((a, b) => compareSetRelease(a, b, 'desc') || compareCollectorNumbers(collector(a), collector(b), 'asc') || naturalCmp(name(a), name(b)));
    case 'diff-up':
      return list.sort((a, b) => comparePriceDiff(price(a), mkt(a), price(b), mkt(b), 'asc') || naturalCmp(name(a), name(b)));
    case 'diff-down':
      return list.sort((a, b) => comparePriceDiff(price(a), mkt(a), price(b), mkt(b), 'desc') || naturalCmp(name(a), name(b)));
    case 'location-up':
      return list.sort((a, b) => compareLocationValues(rowLocationText(a), rowLocationText(b), { dir: 'asc' }) || naturalCmp(name(a), name(b)));
    case 'location-down':
      return list.sort((a, b) => compareLocationValues(rowLocationText(a), rowLocationText(b), { dir: 'desc' }) || naturalCmp(name(a), name(b)));
    case 'condition-up':
      return list.sort((a, b) => (condRank(a) - condRank(b)) || naturalCmp(name(a), name(b)));
    case 'condition-down':
      return list.sort((a, b) => (condRank(b) - condRank(a)) || naturalCmp(name(a), name(b)));
    case 'newest':
    default:
      return list.sort((a, b) => created(b).localeCompare(created(a)));
  }
}

/**
 * Titles view: one block per card name, in the order the rows were sorted.
 * Price high → low therefore puts the name of the dearest listing first.
 */
export function groupInventoryTitles(rows) {
  const groups = new Map();
  const order = [];
  for (const row of Array.isArray(rows) ? rows : []) {
    const title = String(row?.cardName || row?.name || 'Listing');
    let group = groups.get(title);
    if (!group) {
      group = {
        title,
        printings: new Set(),
        postingCount: 0,
        copies: 0,
        askingPkn: 0,
        postings: [],
      };
      groups.set(title, group);
      order.push(group);
    }
    const id = String(row?.cardId || row?.card_id || '');
    if (id) group.printings.add(id);
    const qty = Math.max(0, Number(row?.quantityAvailable ?? row?.quantity_available ?? 0) || 0);
    const price = Number(row?.pricePkn ?? row?.price_pkn ?? 0) || 0;
    group.postingCount += 1;
    group.copies += qty;
    group.askingPkn += qty * price;
    group.postings.push(row);
  }
  return order.map((group) => ({ ...group, printings: group.printings.size }));
}

/** Distinct condition/language/box facets present in the rows, for the filter controls. */
export function inventoryFacets(rows) {
  const list = Array.isArray(rows) ? rows : [];
  const conditions = new Set();
  const languages = new Set();
  const locations = new Set();
  const boxMap = new Map();
  let unlocatedCount = 0;
  for (const row of list) {
    const condition = String(row?.condition || 'NM').trim().toUpperCase();
    if (condition) conditions.add(condition);
    const language = String(row?.language || '').trim().toUpperCase();
    if (language) languages.add(language);
    const loc = rowLocationText(row);
    if (!loc) {
      unlocatedCount += 1;
      continue;
    }
    const parsed = parseListingLocation(loc);
    const box = parsed.box;
    if (box) {
      locations.add(box);
      const key = box.toLowerCase();
      let entry = boxMap.get(key);
      if (!entry) {
        entry = { name: box, count: 0, stacks: new Map(), positions: new Map() };
        boxMap.set(key, entry);
      }
      entry.count += 1;
      // Only 3-part locations (`box·stack·pos`) prove divider stacks exist, matching groupBoxStacks.
      if (parsed.position != null && parsed.stack != null) {
        entry.stacks.set(parsed.stack, (entry.stacks.get(parsed.stack) || 0) + 1);
      } else if (parsed.stack != null) {
        entry.positions.set(parsed.stack, (entry.positions.get(parsed.stack) || 0) + 1);
      }
    }
    if (loc && loc !== box) locations.add(loc);
  }
  const boxes = [...boxMap.values()]
    .map((entry) => {
      const positions = [...entry.positions.entries()]
        .sort((a, b) => a[0] - b[0])
        .map(([position, count]) => ({ position, count }));
      const positionRange = positions.length
        ? { min: positions[0].position, max: positions[positions.length - 1].position }
        : null;
      return {
        name: entry.name,
        count: entry.count,
        stacks: [...entry.stacks.entries()]
          .sort((a, b) => a[0] - b[0])
          .map(([stack, count]) => ({ stack, count })),
        positions,
        positionRange,
      };
    })
    .sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));
  return {
    conditions: [...conditions].sort(),
    languages: [...languages].sort(),
    locations: [...locations].sort((a, b) => a.localeCompare(b)),
    boxes,
    unlocatedCount,
  };
}

/** Stack key: identical printing in the same grade + foil facets. */
export function inventoryStackKey(row) {
  const facets = [
    row?.cardId || row?.card_id,
    String(row?.condition || 'NM').toUpperCase(),
    String(row?.language || '').toUpperCase(),
    row?.reverse === true ? 'rev' : '',
    (row?.firstEdition ?? row?.first_edition) === true ? '1st' : '',
    row?.graded === true ? 'graded' : '',
  ];
  return facets.map((part) => String(part ?? '')).join('|');
}

/**
 * Group location rows into stacks — same printing, grade and foil facets —
 * with the posting count and summed copies per stack. Ordered by posting
 * count desc (the busiest stack first), then copies, then name.
 */
export function groupInventoryStacks(rows) {
  const list = Array.isArray(rows) ? rows : [];
  const stacks = new Map();
  for (const row of list) {
    const key = inventoryStackKey(row);
    const stack = stacks.get(key) || {
      key,
      cardId: row?.cardId || row?.card_id,
      marketplaceGame: row?.marketplaceGame || row?.marketplace_game || '',
      cardName: row?.cardName || row?.name || 'Listing',
      setName: row?.setName || row?.set_name || '',
      collectorNumber: row?.collectorNumber || row?.collector_number || '',
      cardImageUrl: row?.cardImageUrl || row?.card_image_url || '',
      condition: row?.condition || 'NM',
      language: row?.language || '',
      location: row?.location || '',
      postings: [],
    };
    stack.postings.push(row);
    stacks.set(key, stack);
  }
  const grouped = [...stacks.values()];
  for (const stack of grouped) {
    stack.postingCount = stack.postings.length;
    stack.copies = stack.postings.reduce(
      (sum, row) => sum + Math.max(0, Number(row?.quantityAvailable ?? row?.quantity_available ?? 0) || 0),
      0,
    );
  }
  return grouped.sort((a, b) =>
    b.postingCount - a.postingCount
    || b.copies - a.copies
    || a.cardName.localeCompare(b.cardName));
}

/** Scope check for a pricing strategy against a listing row (SPA twin of the handler's rule). */
export function strategyMatchesListing(strategy, row) {
  if (!strategy || strategy.enabled === false) return false;
  if (strategy.condition && String(row?.condition || 'NM').toUpperCase() !== strategy.condition) return false;
  if (strategy.language && String(row?.language || '').toUpperCase() !== strategy.language) return false;
  return true;
}

/**
 * Parse a listing location into { box, stack, position, structured }.
 * Grammar (scan slotText + PowerTools CSV):
 *   `box`                → bare box, no slot
 *   `box·7`              → stack 7
 *   `box·7-9`            → stacks 7..9 (qty spanning dividers)
 *   `box·3·5`            → stack 3, position 5
 *   `box·3·5-9`          → stack 3, positions 5..9
 *   `box·3·5–9·2`        → spanning stacks 3..9 (en dash), ended at position 2
 * `·`/`•` are separators; the box is everything before the first one.
 */
export function parseListingLocation(raw) {
  const text = String(raw || '').trim();
  if (!text) return { box: '', stack: null, position: null, structured: false };
  const sepIndex = text.search(/[·•]/);
  if (sepIndex === -1) {
    return { box: text, stack: null, position: null, structured: false };
  }
  const box = text.slice(0, sepIndex).trim();
  const tail = text.slice(sepIndex + 1);
  // Dashes delimit a range inside one slot, not a new stack/position field.
  const numbers = tail.split(/[·•]/).map((part) => parseInt(part, 10)).filter((n) => Number.isFinite(n) && n > 0);
  const stack = numbers.length ? numbers[0] : null;
  const position = numbers.length > 1 ? numbers[1] : null;
  return { box, stack, position, structured: stack != null };
}

/** The box a listing belongs to (everything before the first slot separator). */
export function listingBox(raw) {
  return parseListingLocation(raw).box;
}

/**
 * Case-insensitive box match: does a stored location (which may carry a
 * ·stack-position suffix) belong to the box a URL names? A hand-typed slug
 * matches across casing.
 */
export function sameListingBox(raw, box) {
  const left = listingBox(raw).trim().toLowerCase();
  const right = listingBox(box).trim().toLowerCase();
  return Boolean(left) && left === right;
}

/** Match a location page to its whole box, including numbered slots. */
export function inventoryRowsForLocation(rows, location) {
  if (!listingBox(location)) return [];
  return (Array.isArray(rows) ? rows : [])
    .filter((row) => sameListingBox(row?.location, location));
}

/**
 * Explicit divider stacks for one box, ordered by stack number asc,
 * followed by flat box positions. A two-part location is a flat position;
 * only a location carrying an intra-stack position proves a divider exists.
 * each stack's postings ordered by position asc, then date, then id.
 */
export function groupBoxStacks(rows, box) {
  const wanted = String(box || '').trim();
  const list = (Array.isArray(rows) ? rows : [])
    .map((row) => ({ row, parsed: parseListingLocation(row?.location) }))
    .filter((entry) => entry.parsed.box
      && entry.parsed.box.toLowerCase() === wanted.toLowerCase());
  const stacks = new Map();
  for (const { row, parsed } of list) {
    const stackNo = parsed.position == null ? 0 : (parsed.stack ?? 0);
    const stack = stacks.get(stackNo) || { stack: stackNo, postings: [] };
    const fields = String(row?.location || '').trim().split(/[·•]/);
    const positionText = fields[parsed.position == null ? 1 : 2] || '';
    const slotPosition = parsed.position ?? parsed.stack;
    const end = listingSlotEnd(row?.location);
    const slotPositionEnd = parsed.position == null
      ? (end.stack ?? slotPosition)
      : (end.stack === parsed.stack ? (end.position ?? slotPosition) : slotPosition);
    stack.postings.push({
      ...row,
      slotPosition,
      slotPositionEnd,
      slotPositionText: /^\d+(?:[-–—]\d+)?$/.test(positionText) ? positionText : '',
    });
    stacks.set(stackNo, stack);
  }
  const order = (a, b) => {
    const ap = a.slotPosition ?? Number.MAX_SAFE_INTEGER;
    const bp = b.slotPosition ?? Number.MAX_SAFE_INTEGER;
    if (ap !== bp) return ap - bp;
    return String(a.createdAt || a.created_at || '').localeCompare(String(b.createdAt || b.created_at || ''))
      || String(a.id || '').localeCompare(String(b.id || ''));
  };
  return [...stacks.values()]
    .map((stack) => {
      stack.postings.sort(order);
      stack.postingCount = stack.postings.length;
      stack.copies = stack.postings.reduce(
        (sum, row) => sum + Math.max(0, Number(row?.quantityAvailable ?? row?.quantity_available ?? 0) || 0),
        0,
      );
      return stack;
    })
    .sort((a, b) => (a.stack === 0 ? 1 : b.stack === 0 ? -1 : a.stack - b.stack));
}

/**
 * Where a listing's slot ends: { box, stack, position } (position null when
 * the location names a whole stack). `box·3·5-9` ends at 3·9, `box·3·5–9·2`
 * at 9·2, `box·7-9` at stack 9.
 */
export function listingSlotEnd(raw) {
  const parsed = parseListingLocation(raw);
  if (!parsed.structured) return { box: parsed.box, stack: null, position: null };
  const text = String(raw || '').trim();
  const tail = text.slice(text.search(/[·•]/) + 1).replace(/\s+/g, '');
  let m = tail.match(/^(\d+)[·•](\d+)[–—](\d+)[·•](\d+)$/);
  if (m) return { box: parsed.box, stack: Number(m[3]), position: Number(m[4]) };
  m = tail.match(/^(\d+)[·•](\d+)-(\d+)$/);
  if (m) return { box: parsed.box, stack: Number(m[1]), position: Number(m[3]) };
  m = tail.match(/^(\d+)[-–—](\d+)$/);
  if (m) return { box: parsed.box, stack: Number(m[2]), position: null };
  return { box: parsed.box, stack: parsed.stack, position: parsed.position };
}

/**
 * Last slot a box already holds, as an absolute card index for `stackSize`
 * (0 = empty box). A whole-stack location (`box·4`) fills stack 4 when stacks
 * hold more than one card.
 */
export function lastOccupiedIndex(rows, box, stackSize = 1) {
  const wanted = String(box || '').trim();
  const size = Math.max(1, Math.trunc(Number(stackSize)) || 1);
  let max = 0;
  for (const row of Array.isArray(rows) ? rows : []) {
    const end = listingSlotEnd(row?.location);
    if (!end.box || end.box !== wanted || end.stack == null) continue;
    const abs = size === 1
      ? end.stack
      : end.position == null
        ? end.stack * size
        : stackPosToIndex(end.stack, Math.min(size, end.position), size);
    if (abs > max) max = abs;
  }
  return max;
}

/**
 * Boxes in the order the rows are given (newest listing first). The first
 * name is the box the seller used last. Casing is kept from that first row.
 */
export function recentBoxes(rows) {
  const seen = new Set();
  const out = [];
  for (const row of Array.isArray(rows) ? rows : []) {
    const box = listingBox(row?.location);
    if (!box) continue;
    const key = box.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(box);
  }
  return out;
}

/**
 * Seed map for scan `boxSlots`: bare box location → last absolute index
 * already taken in live inventory. Uses each scan row's stackSize snapshot.
 */
export function occupiedAbsForScanBoxes(scanRows, stockRows) {
  const map = new Map();
  const seen = new Set();
  for (const row of Array.isArray(scanRows) ? scanRows : []) {
    const loc = String(row?.location ?? '').trim();
    if (!loc || seen.has(loc)) continue;
    seen.add(loc);
    const snap = row.defaultsSnapshot || row.defaults_snapshot || {};
    const size = Math.max(1, Math.trunc(Number(snap.stackSize)) || 1);
    const last = lastOccupiedIndex(stockRows, loc, size);
    if (last > 0) map.set(loc, last);
  }
  return map;
}

/**
 * Next free position inside one stack (the seller typed that stack), or null
 * when nothing is stored there yet. Returns size + 1 when the stack is full.
 */
export function nextPositionInStack(rows, box, stack, stackSize = 1) {
  const size = Math.max(1, Math.trunc(Number(stackSize)) || 1);
  const s = Math.trunc(Number(stack)) || 0;
  if (size === 1 || s < 1) return null;
  const top = stackOccupancy(rows, box, size).get(s) || 0;
  return top ? top + 1 : null;
}

/**
 * What a box already holds, stack by stack: Map stack number → highest
 * position taken there, from stored listing locations (`box·4·12`, `box·7-9`,
 * `box·3·5–9·2`). A stack a location only passes through is full; a location
 * without a position (`box·7`) names the whole stack, so it is full too.
 */
export function stackOccupancy(rows, box, stackSize = 1) {
  const wanted = String(box || '').trim().toLowerCase();
  const size = Math.max(1, Math.trunc(Number(stackSize)) || 1);
  const tops = new Map();
  if (!wanted) return tops;
  for (const row of Array.isArray(rows) ? rows : []) {
    const start = parseListingLocation(row?.location);
    const end = listingSlotEnd(row?.location);
    if (!end.box || end.box.trim().toLowerCase() !== wanted || end.stack == null) continue;
    const from = Math.max(1, Math.min(9999, start.stack ?? end.stack));
    const to = Math.max(from, Math.min(9999, end.stack));
    for (let s = from; s <= to; s += 1) {
      const top = s < to || end.position == null ? size : Math.min(size, end.position);
      if (top > (tops.get(s) || 0)) tops.set(s, top);
    }
  }
  return tops;
}

/**
 * Seed map for scan `nextBoxPositions`: box location → stack → highest
 * position the stock in that box occupies. Uses each scan row's stackSize
 * snapshot, like `occupiedAbsForScanBoxes`.
 */
export function occupancyForScanBoxes(scanRows, stockRows) {
  const map = new Map();
  const seen = new Set();
  for (const row of Array.isArray(scanRows) ? scanRows : []) {
    const loc = String(row?.location ?? '').trim();
    if (!loc || seen.has(loc)) continue;
    seen.add(loc);
    const snap = row.defaultsSnapshot || row.defaults_snapshot || {};
    const size = Math.max(1, Math.trunc(Number(snap.stackSize)) || 1);
    const tops = stackOccupancy(stockRows, loc, size);
    if (tops.size) map.set(loc, tops);
  }
  return map;
}

/** Highest stack number a seller already occupies in a box (inventory hint). */
export function maxOccupiedStack(rows, box) {
  const wanted = String(box || '').trim();
  let max = 0;
  for (const row of Array.isArray(rows) ? rows : []) {
    const parsed = parseListingLocation(row?.location);
    if (wanted && parsed.box !== wanted) continue;
    if (parsed.stack != null && parsed.stack > max) max = parsed.stack;
  }
  return max;
}

/**
 * Filter grouped box stacks by exact position (or inclusive `[min, max]` range),
 * free-text card/set/location query, and optional marketplace game slug.
 */
export function filterBoxStacks(stacks, {
  position = null,
  range = null,
  query = '',
  game = '',
} = {}) {
  const wantPos = Number.isFinite(Number(position)) && Number(position) > 0 ? Math.trunc(Number(position)) : null;
  const wantRange = Array.isArray(range) && range.length === 2
    && Number.isFinite(Number(range[0])) && Number.isFinite(Number(range[1]))
    ? [Math.trunc(Number(range[0])), Math.trunc(Number(range[1]))]
    : null;
  const needle = String(query || '').trim().toLowerCase();
  const wantGame = String(game || '').trim().toLowerCase();
  const out = [];
  for (const stack of Array.isArray(stacks) ? stacks : []) {
    const postings = (stack.postings || []).filter((row) => {
      if (wantGame) {
        const g = String(row?.marketplaceGame || row?.marketplace_game || 'pokemon').trim().toLowerCase();
        if (g !== wantGame) return false;
      }
      if (wantPos != null) {
        const start = row.slotPosition;
        const end = row.slotPositionEnd ?? start;
        if (start == null || wantPos < start || wantPos > end) return false;
      } else if (wantRange) {
        const start = row.slotPosition;
        const end = row.slotPositionEnd ?? start;
        if (start == null || end < wantRange[0] || start > wantRange[1]) return false;
      }
      if (needle) {
        const hay = [
          row?.cardName || row?.name,
          row?.setName || row?.set_name,
          row?.collectorNumber || row?.collector_number,
          rowLocationText(row),
        ].map((p) => String(p || '').toLowerCase()).join(' ');
        if (!hay.includes(needle)) return false;
      }
      return true;
    });
    if (!postings.length) continue;
    const copies = postings.reduce(
      (sum, row) => sum + Math.max(0, Number(row?.quantityAvailable ?? row?.quantity_available ?? 0) || 0),
      0,
    );
    out.push({
      ...stack,
      postings,
      postingCount: postings.length,
      copies,
    });
  }
  return out;
}

/**
 * Distinct positions (≤ maxChips) or compact numeric ranges (> maxChips) for
 * quick navigation inside a physical box (`LocationBoard`).
 */
export function boxPositionBuckets(stacks, { maxChips = 24 } = {}) {
  const counts = new Map();
  for (const stack of Array.isArray(stacks) ? stacks : []) {
    for (const row of stack.postings || []) {
      const pos = row.slotPosition;
      if (!Number.isFinite(pos) || pos <= 0) continue;
      counts.set(pos, (counts.get(pos) || 0) + 1);
    }
  }
  const sorted = [...counts.entries()].sort((a, b) => a[0] - b[0]);
  if (!sorted.length) return { mode: 'chips', items: [], min: null, max: null };
  const min = sorted[0][0];
  const max = sorted[sorted.length - 1][0];
  if (sorted.length <= maxChips) {
    return {
      mode: 'chips',
      min,
      max,
      items: sorted.map(([pos, count]) => ({
        key: String(pos),
        label: String(pos),
        min: pos,
        max: pos,
        count,
      })),
    };
  }
  // Bucket into ~10-12 clean ranges based on actual occupied positions.
  const bucketCount = Math.min(12, Math.max(4, Math.ceil(sorted.length / 8)));
  const perBucket = Math.ceil(sorted.length / bucketCount);
  const items = [];
  for (let i = 0; i < sorted.length; i += perBucket) {
    const slice = sorted.slice(i, i + perBucket);
    const lo = slice[0][0];
    const hi = slice[slice.length - 1][0];
    const count = slice.reduce((sum, [, c]) => sum + c, 0);
    items.push({
      key: `${lo}-${hi}`,
      label: lo === hi ? String(lo) : `${lo}–${hi}`,
      min: lo,
      max: hi,
      count,
    });
  }
  return { mode: 'ranges', min, max, items };
}

/**
 * Other TCG slugs stored in the same physical box (from `fetchSellerBoxSlots`),
 * excluding `primaryGame`.
 */
export function extractBoxExtraGames(slotRows, primaryGame = 'pokemon') {
  const primary = String(primaryGame || 'pokemon').trim().toLowerCase();
  const seen = new Set();
  for (const row of Array.isArray(slotRows) ? slotRows : []) {
    const g = String(row?.game || row?.marketplaceGame || row?.marketplace_game || '').trim().toLowerCase();
    if (!g || g === primary) continue;
    seen.add(g);
  }
  return [...seen].sort();
}

/**
 * Merge a physical box's listings across `primaryRows` and `extraByGame`
 * (`{ [gameId]: rows }`), keeping only rows belonging to `boxName` and deduping
 * by listing id while stamping `marketplaceGame` onto each row.
 */
export function mergeBoxRows(primaryRows, extraByGame, boxName, primaryGame = 'pokemon') {
  const wanted = listingBox(boxName);
  if (!wanted) return [];
  const seen = new Set();
  const out = [];
  const push = (rows, fallbackGame) => {
    for (const row of Array.isArray(rows) ? rows : []) {
      if (!sameListingBox(row?.location, wanted)) continue;
      const id = String(row?.id || row?.listingId || '');
      if (id && seen.has(id)) continue;
      if (id) seen.add(id);
      const g = row?.marketplaceGame || row?.marketplace_game || fallbackGame;
      out.push(g && !row?.marketplaceGame ? { ...row, marketplaceGame: g } : row);
    }
  };
  push(primaryRows, primaryGame);
  for (const [gameId, list] of Object.entries(extraByGame || {})) {
    push(list, gameId);
  }
  return out;
}
