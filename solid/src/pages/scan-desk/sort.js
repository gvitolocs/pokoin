/**
 * Pure display-order sorting for the Scan desk queue (Table & Grid).
 *
 * IMPORTANT: Sorting operates ONLY on the display list — `storageList` stays
 * untouched in server storage order so box slots, row `#` numbers, and live
 * pricing intents never shift when the seller sorts the view.
 */

// Relative imports so `node --test` loads this module without Vite's alias.
import { CONDITIONS, FINISHES } from '../../../../market/src/scan-model.js';
import {
  compareCollectorNumbers,
  compareLocationValues,
  comparePriceDiff,
  compareRarities,
  compareSetRelease,
} from '../../../../market/src/card-sort-fields.js';

export const SCAN_SORT_KEY = 'pokoin.scanSort';

export const DEFAULT_SCAN_SORT = Object.freeze({ field: 'order', dir: 'desc' });

const PRICE_ONLY_FIELDS = new Set(['price', 'unpriced', 'pricing', 'diff']);

const DEFAULT_DIR = Object.freeze({
  order: 'desc',
  card: 'asc',
  collector: 'asc',
  rarity: 'desc',
  release: 'desc',
  set: 'asc',
  language: 'asc',
  condition: 'asc',
  finish: 'asc',
  flags: 'desc',
  location: 'asc',
  quantity: 'desc',
  price: 'desc',
  diff: 'desc',
  unpriced: 'asc',
  pricing: 'asc',
  state: 'asc',
});

const CONDITION_RANK = new Map(CONDITIONS.map((c, i) => [c, i]));
const FINISH_RANK = new Map(FINISHES.map((f, i) => [f.value, i]));

const naturalCompare = (a, b) => String(a || '').localeCompare(String(b || ''), undefined, {
  numeric: true,
  sensitivity: 'base',
});

/** Valid sort state, falling back to newest-first (`order:desc`). */
export function normalizeScanSort(input, { isCollection = false } = {}) {
  const field = typeof input?.field === 'string' && Object.prototype.hasOwnProperty.call(DEFAULT_DIR, input.field)
    ? input.field
    : DEFAULT_SCAN_SORT.field;
  if (isCollection && PRICE_ONLY_FIELDS.has(field)) return DEFAULT_SCAN_SORT;
  const dir = input?.dir === 'asc' || input?.dir === 'desc' ? input.dir : DEFAULT_DIR[field];
  return { field, dir };
}

/** Serialize as `field:dir` for `<select>` values and localStorage. */
export function scanSortValue(sort, opts) {
  const norm = normalizeScanSort(sort, opts);
  return `${norm.field}:${norm.dir}`;
}

/** Parse a `field:dir` string back into `{ field, dir }`. */
export function parseScanSort(raw, opts) {
  const [field, dir] = String(raw || '').split(':');
  return normalizeScanSort({ field, dir }, opts);
}

export function readScanSort(store) {
  try {
    const raw = store?.getItem?.(SCAN_SORT_KEY);
    return raw ? parseScanSort(raw) : DEFAULT_SCAN_SORT;
  } catch (_) {
    return DEFAULT_SCAN_SORT;
  }
}

export function writeScanSort(store, sort) {
  const norm = normalizeScanSort(sort);
  try {
    store?.setItem?.(SCAN_SORT_KEY, scanSortValue(norm));
  } catch (_) {
    // private mode / disabled storage
  }
  return norm;
}

/**
 * Click on a column header: first click activates that column's natural order,
 * second click reverses it.
 */
export function toggleScanSort(current, field) {
  if (!Object.prototype.hasOwnProperty.call(DEFAULT_DIR, field)) return normalizeScanSort(current);
  const norm = normalizeScanSort(current);
  if (norm.field === field) {
    return { field, dir: norm.dir === 'asc' ? 'desc' : 'asc' };
  }
  return { field, dir: DEFAULT_DIR[field] };
}

/** Options shown in the Scan Desk Sort dropdown (Table & Grid). */
export function scanSortOptions({ isCollection = false } = {}) {
  const base = [
    { value: 'order:desc', label: 'Newest' },
    { value: 'order:asc', label: 'Oldest' },
    { value: 'card:asc', label: 'Name ↑' },
    { value: 'card:desc', label: 'Name ↓' },
    { value: 'collector:asc', label: 'Collector No. ↑' },
    { value: 'collector:desc', label: 'Collector No. ↓' },
    { value: 'rarity:asc', label: 'Rarity ↑' },
    { value: 'rarity:desc', label: 'Rarity ↓' },
    { value: 'release:asc', label: 'Set release ↑' },
    { value: 'release:desc', label: 'Set release ↓' },
  ];
  if (!isCollection) {
    base.push(
      { value: 'price:asc', label: 'Price ↑' },
      { value: 'price:desc', label: 'Price ↓' },
      { value: 'diff:asc', label: '% Diff ↑' },
      { value: 'diff:desc', label: '% Diff ↓' },
      { value: 'unpriced:asc', label: 'Unpriced' },
    );
  }
  base.push(
    { value: 'location:asc', label: 'Location ↑' },
    { value: 'location:desc', label: 'Location ↓' },
    { value: 'set:asc', label: 'Set / #' },
    { value: 'condition:asc', label: 'Condition' },
    { value: 'language:asc', label: 'Language' },
    { value: 'finish:asc', label: 'Finish' },
    { value: 'flags:desc', label: 'Flags' },
    { value: 'quantity:desc', label: 'Qty ↓' },
  );
  if (!isCollection) {
    base.push({ value: 'pricing:asc', label: 'Pricing' });
  }
  base.push({ value: 'state:asc', label: 'State' });
  return base;
}

/** Numeric rank for Flags column: flagged cards rank higher on desc. */
function flagRank(row) {
  return (row?.firstEdition ? 4 : 0) + (row?.signed ? 2 : 0) + (row?.altered ? 1 : 0);
}

/** Attention severity rank: lower = needs attention sooner. */
function stateRank(row, problem) {
  if (row?.status === 'submitted') return 6;
  if (problem === 'no_printing') return 0;
  if (problem) return 1;
  if (row?.recognitionState === 'unmatched' || row?.recognitionState === 'ambiguous') {
    return row?.reviewed ? 4 : 2;
  }
  if (row?.recognitionState === 'manual') return 3;
  return 5;
}

/** Unpriced priority rank: 0 = red no-price miss, 1 = other unpriced, 2 = priced. */
function unpricedBucket(row, reason) {
  if (Number(row?.pricePkn) > 0) return 2;
  return reason ? 0 : 1;
}

/**
 * Sort `storageList` into display order without mutating `storageList`.
 * Tie-breaker is always newest-first (`storageIndex desc`) so identical values
 * keep a stable, predictable order.
 */
export function sortScanRows(storageList, sort, ctx = {}) {
  const rows = Array.isArray(storageList) ? storageList : [];
  const { field, dir } = normalizeScanSort(sort, { isCollection: Boolean(ctx.isCollection) });
  if (rows.length <= 1) return [...rows];

  const numbers = ctx.numbers instanceof Map ? ctx.numbers : null;
  const slots = ctx.slots instanceof Map ? ctx.slots : null;
  const problemOf = typeof ctx.problemOf === 'function' ? ctx.problemOf : () => '';
  const reasonOf = typeof ctx.reasonOf === 'function' ? ctx.reasonOf : () => '';
  const pricingLabelOf = typeof ctx.pricingLabelOf === 'function' ? ctx.pricingLabelOf : () => '';
  const marketPriceOf = typeof ctx.marketPriceOf === 'function' ? ctx.marketPriceOf : () => null;

  const indexOf = (row, fallback) => (numbers && numbers.has(row.id) ? numbers.get(row.id) : fallback);
  const sign = dir === 'asc' ? 1 : -1;

  const decorated = rows.map((row, i) => ({
    row,
    idx: indexOf(row, i),
    problem: field === 'state' ? String(problemOf(row) || '') : '',
    reason: field === 'price' || field === 'unpriced' ? String(reasonOf(row) || '') : '',
    pricingLabel: field === 'pricing' ? String(pricingLabelOf(row) || '') : '',
    marketPrice: field === 'diff' ? marketPriceOf(row) : null,
    slot: field === 'location' ? (slots?.get(row.id) || null) : null,
  }));

  decorated.sort((a, b) => {
    let cmp = 0;
    const ra = a.row;
    const rb = b.row;

    switch (field) {
      case 'order':
        cmp = (a.idx - b.idx) * sign;
        break;

      case 'card': {
        const na = String(ra.cardName || '').trim();
        const nb = String(rb.cardName || '').trim();
        if (!na !== !nb) {
          cmp = na ? -1 : 1;
        } else {
          cmp = naturalCompare(na, nb) * sign;
          if (!cmp) cmp = naturalCompare(ra.setName, rb.setName) * sign;
          if (!cmp) cmp = naturalCompare(ra.collectorNumber, rb.collectorNumber) * sign;
        }
        break;
      }

      case 'collector':
        cmp = compareCollectorNumbers(ra.collectorNumber, rb.collectorNumber, dir);
        if (!cmp) cmp = naturalCompare(ra.setName, rb.setName);
        if (!cmp) cmp = naturalCompare(ra.cardName, rb.cardName);
        break;

      case 'rarity':
        cmp = compareRarities(ra, rb, dir);
        if (!cmp) cmp = naturalCompare(ra.cardName, rb.cardName);
        break;

      case 'release':
        cmp = compareSetRelease(ra, rb, dir);
        if (!cmp) cmp = compareCollectorNumbers(ra.collectorNumber, rb.collectorNumber, 'asc');
        if (!cmp) cmp = naturalCompare(ra.cardName, rb.cardName);
        break;

      case 'set': {
        const sa = String(ra.setName || '').trim();
        const sb = String(rb.setName || '').trim();
        if (!sa !== !sb) {
          cmp = sa ? -1 : 1;
        } else {
          cmp = naturalCompare(sa, sb) * sign;
          if (!cmp) cmp = compareCollectorNumbers(ra.collectorNumber, rb.collectorNumber, dir);
          if (!cmp) cmp = naturalCompare(ra.cardName, rb.cardName) * sign;
        }
        break;
      }

      case 'language':
        cmp = naturalCompare(ra.language || 'EN', rb.language || 'EN') * sign;
        if (!cmp) cmp = naturalCompare(ra.cardName, rb.cardName);
        break;

      case 'condition': {
        const ca = CONDITION_RANK.has(ra.condition) ? CONDITION_RANK.get(ra.condition) : 99;
        const cb = CONDITION_RANK.has(rb.condition) ? CONDITION_RANK.get(rb.condition) : 99;
        cmp = (ca - cb) * sign;
        if (!cmp) cmp = naturalCompare(ra.cardName, rb.cardName);
        break;
      }

      case 'finish': {
        const fa = FINISH_RANK.has(ra.foilState) ? FINISH_RANK.get(ra.foilState) : 99;
        const fb = FINISH_RANK.has(rb.foilState) ? FINISH_RANK.get(rb.foilState) : 99;
        cmp = (fa - fb) * sign;
        if (!cmp) cmp = naturalCompare(ra.cardName, rb.cardName);
        break;
      }

      case 'flags':
        cmp = (flagRank(ra) - flagRank(rb)) * sign;
        if (!cmp) cmp = naturalCompare(ra.cardName, rb.cardName);
        break;

      case 'location':
        cmp = compareLocationValues(ra.location, rb.location, { dir, slotA: a.slot, slotB: b.slot });
        if (!cmp) cmp = naturalCompare(ra.cardName, rb.cardName);
        break;

      case 'quantity':
        cmp = ((Number(ra.quantity) || 1) - (Number(rb.quantity) || 1)) * sign;
        if (!cmp) cmp = naturalCompare(ra.cardName, rb.cardName);
        break;

      case 'price': {
        const pa = Number(ra.pricePkn) > 0 ? Number(ra.pricePkn) : null;
        const pb = Number(rb.pricePkn) > 0 ? Number(rb.pricePkn) : null;
        if (pa == null && pb == null) {
          // Among unpriced rows, red no-price misses come first.
          cmp = unpricedBucket(ra, a.reason) - unpricedBucket(rb, b.reason);
        } else if (pa == null || pb == null) {
          // Asc puts unpriced first so 1 click surfaces missing prices; desc puts highest first.
          cmp = pa == null ? (dir === 'asc' ? -1 : 1) : (dir === 'asc' ? 1 : -1);
        } else {
          cmp = (pa - pb) * sign;
        }
        break;
      }

      case 'diff':
        cmp = comparePriceDiff(ra.pricePkn, a.marketPrice, rb.pricePkn, b.marketPrice, dir);
        if (!cmp) cmp = naturalCompare(ra.cardName, rb.cardName);
        break;

      case 'unpriced': {
        const ba = unpricedBucket(ra, a.reason);
        const bb = unpricedBucket(rb, b.reason);
        cmp = (ba - bb) * sign;
        if (!cmp && ba === 2) {
          // Priced rows sorted highest-to-lowest below the unpriced ones.
          cmp = (Number(rb.pricePkn) || 0) - (Number(ra.pricePkn) || 0);
        }
        break;
      }

      case 'pricing':
        cmp = naturalCompare(a.pricingLabel, b.pricingLabel) * sign;
        if (!cmp) cmp = naturalCompare(ra.cardName, rb.cardName);
        break;

      case 'state':
        cmp = (stateRank(ra, a.problem) - stateRank(rb, b.problem)) * sign;
        if (!cmp) cmp = naturalCompare(ra.cardName, rb.cardName);
        break;

      default:
        cmp = b.idx - a.idx;
        break;
    }

    if (cmp !== 0) return cmp;
    // Stable fallback: newest scanned first.
    return b.idx - a.idx;
  });

  return decorated.map((entry) => entry.row);
}
