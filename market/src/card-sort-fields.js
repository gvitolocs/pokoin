/**
 * Shared card-field comparators for Scan Desk and MyPokoin Live Listings:
 * - Collector No. (strips `#Rarity | ` prefixes, compares numeric runs naturally)
 * - Rarity (reads explicit rarity / rarityKind / `#Rarity | 209/193` prefix)
 * - Set release date / expansion order (date, expansionSort / setOrder, fallback setName)
 * - % Difference vs market price (`((ask - market) / market) * 100`)
 * - Location name + box/stack/position (blanks always sorted last)
 */

import { naturalCmp, parseSlot } from './zero-sort.js';

const cmp = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

/** Present values first in BOTH asc and desc; missing values always sort last. */
export function comparePresentFirst(a, b, dir = 'asc', compare = cmp) {
  if (a != null && b != null) return (dir === 'desc' ? -1 : 1) * compare(a, b);
  if (a != null) return -1;
  if (b != null) return 1;
  return 0;
}

/**
 * Clean collector number token from a row's `collectorNumber` / `collector_number`.
 * Handles Pokémon CardTrader strings like `#Illustration Rare | 209/193` → `209/193`.
 */
export function extractCollectorNumber(raw) {
  const text = String(raw || '').trim();
  if (!text) return '';
  const pipe = text.lastIndexOf('|');
  const tail = pipe >= 0 ? text.slice(pipe + 1) : text;
  return tail.replace(/^#+\s*/, '').trim();
}

/**
 * Parse collector number into a sortable structure:
 * - Pure/leading numbers (`4/102`, `058/102`, `209/193`) sort numerically first (`bucket = 0`)
 * - Prefixed codes (`SV001`, `TG05/TG30`, `SWSH012`) sort after (`bucket = 1`) with natural compare
 */
function collectorSortParts(raw) {
  const token = extractCollectorNumber(raw);
  if (!token) return null;
  const numMatch = /^(\d+)(?:\s*\/\s*(\d+))?(.*)$/.exec(token);
  if (numMatch) {
    return {
      bucket: 0,
      num: Number.parseInt(numMatch[1], 10),
      denom: numMatch[2] ? Number.parseInt(numMatch[2], 10) : 0,
      tail: (numMatch[3] || '').trim(),
      token,
    };
  }
  return { bucket: 1, num: 0, denom: 0, tail: token, token };
}

export function compareCollectorNumbers(rawA, rawB, dir = 'asc') {
  const a = collectorSortParts(rawA);
  const b = collectorSortParts(rawB);
  return comparePresentFirst(a, b, dir, (x, y) => (
    cmp(x.bucket, y.bucket)
    || cmp(x.num, y.num)
    || cmp(x.denom, y.denom)
    || naturalCmp(x.tail, y.tail)
    || naturalCmp(x.token, y.token)
  ));
}

const EXACT_RARITY_RANK = Object.freeze({
  common: 0,
  c: 0,
  uncommon: 1,
  u: 1,
  uc: 1,
  rare: 2,
  r: 2,
  'holo rare': 3,
  'rare holo': 3,
  'super rare': 3,
  sr: 3,
  mythic: 4,
  'mythic rare': 4,
  epic: 4,
  'reverse holo': 4,
  'reverse holo rare': 4,
  'double rare': 5,
  rr: 5,
  'amazing rare': 5,
  'radiant rare': 5,
  'shiny rare': 5,
  'ace spec rare': 6,
  'ultra rare': 6,
  ur: 6,
  'full art': 6,
  'shiny ultra rare': 7,
  'illustration rare': 7,
  ir: 7,
  'art rare': 7,
  ar: 7,
  'alternate art': 8,
  'alt art': 8,
  'special illustration rare': 8,
  sir: 8,
  'special art rare': 8,
  sar: 8,
  'ultimate rare': 8,
  enchanted: 8,
  'hyper rare': 9,
  hr: 9,
  'secret rare': 9,
  'secret': 9,
  'gold rare': 9,
  gold: 9,
  rainbow: 9,
  'ghost rare': 9,
  ghost: 9,
  showcase: 9,
  overnumbered: 9,
  'starlight rare': 9,
  'quarter century secret rare': 9,
  promo: 10,
  'black star promo': 10,
});

/** Extract rarity label from explicit fields or a `#Rarity | 209/193` collector line. */
export function extractRarityLabel(row) {
  const direct = String(row?.rarity || '').trim();
  if (direct && direct.toLowerCase() !== 'card') return direct;
  const kind = String(row?.rarityKind || row?.rarity_kind || '').trim();
  if (kind) return kind;
  const cn = String(row?.collectorNumber || row?.collector_number || '').trim();
  const pipe = cn.indexOf('|');
  if (pipe > 0) {
    const prefix = cn.slice(0, pipe).replace(/^#+\s*/, '').trim();
    if (prefix && prefix.toLowerCase() !== 'card') return prefix;
  }
  return '';
}

/** Numeric rarity rank (Common → Secret/Overnumbered/Promo), or null if unknown. */
export function rarityTierRank(row) {
  const label = extractRarityLabel(row);
  if (!label) return null;
  const low = label.toLowerCase().replace(/\s+/g, ' ');
  if (low in EXACT_RARITY_RANK) return EXACT_RARITY_RANK[low];
  if (low.includes('overnumbered') || low.includes('showcase') || low.includes('secret') || low.includes('hyper') || low.includes('gold') || low.includes('ghost') || low.includes('starlight')) return 9;
  if (low.includes('special illustration') || low.includes('special art') || low.includes('alt art') || low.includes('alternate art') || low.includes('enchanted') || low.includes('ultimate')) return 8;
  if (low.includes('illustration') || low.includes('art rare')) return 7;
  if (low.includes('ultra') || low.includes('ace spec') || low.includes('full art')) return 6;
  if (low.includes('double rare') || low.includes('radiant') || low.includes('amazing') || low.includes('shiny')) return 5;
  if (low.includes('mythic') || low.includes('epic') || low.includes('reverse')) return 4;
  if (low.includes('holo') || low.includes('super rare')) return 3;
  if (low.includes('promo')) return 10;
  if (low.includes('uncommon')) return 1;
  if (low.includes('common')) return 0;
  if (low.includes('rare')) return 2;
  return 2.5;
}

export function compareRarities(rowA, rowB, dir = 'asc') {
  const ra = rarityTierRank(rowA);
  const rb = rarityTierRank(rowB);
  const rankCmp = comparePresentFirst(ra, rb, dir);
  if (rankCmp) return rankCmp;
  const la = extractRarityLabel(rowA) || null;
  const lb = extractRarityLabel(rowB) || null;
  return comparePresentFirst(la, lb, dir, naturalCmp);
}

/**
 * Resolve a sortable set release value:
 * 1. Explicit ISO date (`setReleaseDate` / `releaseDate`) → epoch ms
 * 2. Numeric catalog release order (`expansionSort` / `setOrder`)
 * 3. Fallback `setName` / `expansion` natural compare (blanks last)
 */
export function setReleaseSortKey(row) {
  const rawDate = String(
    row?.setReleaseDate || row?.set_release_date || row?.releaseDate || row?.release_date || '',
  ).trim();
  if (rawDate) {
    const ms = Date.parse(rawDate);
    if (Number.isFinite(ms)) return { kind: 0, num: ms, text: '' };
  }
  const order = Number(
    row?.expansionSort ?? row?.expansion_sort ?? row?.setOrder ?? row?.set_order ?? 0,
  );
  if (Number.isFinite(order) && order > 0) {
    return { kind: 1, num: order, text: '' };
  }
  const setName = String(row?.setName || row?.set_name || row?.expansion || '').trim();
  if (setName) return { kind: 2, num: 0, text: setName };
  return null;
}

export function compareSetRelease(rowA, rowB, dir = 'asc') {
  const a = setReleaseSortKey(rowA);
  const b = setReleaseSortKey(rowB);
  return comparePresentFirst(a, b, dir, (x, y) => {
    if (x.kind !== y.kind) return cmp(x.kind, y.kind);
    if (x.kind === 2) return naturalCmp(x.text, y.text);
    return cmp(x.num, y.num);
  });
}

/** Percentage difference between ask and market comp: `((ask - mkt) / mkt) * 100`. */
export function priceDiffPercent(askPkn, marketPkn) {
  const ask = Number(askPkn);
  const market = Number(marketPkn);
  if (!Number.isFinite(ask) || !Number.isFinite(market) || ask <= 0 || market <= 0) return null;
  return ((ask - market) / market) * 100;
}

export function comparePriceDiff(askA, mktA, askB, mktB, dir = 'asc') {
  return comparePresentFirst(priceDiffPercent(askA, mktA), priceDiffPercent(askB, mktB), dir);
}

/**
 * Location comparator: box name natural compare → stack → slot position.
 * Empty locations always sort last in BOTH asc and desc so `Location ↓` never
 * floods the top with unlocated rows.
 */
export function compareLocationValues(locA, locB, { dir = 'asc', slotA = null, slotB = null } = {}) {
  const aText = String(locA || '').trim();
  const bText = String(locB || '').trim();
  if (!aText && !bText) return 0;
  if (!aText) return 1;
  if (!bText) return -1;
  const pa = parseSlot(aText);
  const pb = parseSlot(bText);
  const sign = dir === 'desc' ? -1 : 1;
  const boxCmp = naturalCmp(pa.box, pb.box) * sign;
  if (boxCmp) return boxCmp;
  const stackCmp = comparePresentFirst(pa.stack, pb.stack, dir);
  if (stackCmp) return stackCmp;
  const posA = slotA?.start != null ? Number(slotA.start) : pa.position;
  const posB = slotB?.start != null ? Number(slotB.start) : pb.position;
  return comparePresentFirst(posA, posB, dir);
}
