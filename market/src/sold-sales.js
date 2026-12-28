/** Client sold-graph slices: one card payload, local filter, no per-click API. */

import { cardLanguageQuery, usesAsianCardLanguages, ASIAN_CARD_LANGS } from './locale.js';
import { soldFilterValue } from './sold-graph.js';

export const SOLD_CONDITION_ORDER = ['NM', 'SP', 'MP', 'PL', 'Poor'];
export const SOLD_LANGUAGE_ORDER = [
  'EN', 'IT', 'JP', 'FR', 'DE', 'ES', 'KO', 'ZH', 'ZHT', 'PT', 'NL', 'PL', 'RU', 'ID', 'TH', 'VI',
];

function numberValue(value, fallback = 0) {
  const number = Number(value);
  return Number.isFinite(number) ? number : fallback;
}

function dayKey(value) {
  if (!value) {
    return '';
  }
  if (value instanceof Date && !Number.isNaN(value.getTime())) {
    return value.toISOString().slice(0, 10);
  }
  const match = String(value).match(/^(\d{4}-\d{2}-\d{2})/);
  return match ? match[1] : String(value).slice(0, 10);
}

function roundPkn(value) {
  return Number(numberValue(value).toFixed(2));
}

function commentList(value) {
  const rows = Array.isArray(value) ? value : [];
  const seen = new Set();
  const comments = [];
  for (const row of rows) {
    const text = String(row || '').trim();
    if (text && !seen.has(text)) {
      seen.add(text);
      comments.push(text);
    }
  }
  return comments.slice(0, 8);
}

function sampleCountOf(row = {}) {
  const source = row && typeof row === 'object' ? row : {};
  const samples = Math.max(0, Math.trunc(numberValue(source.sampleCount ?? source.sample_count)));
  if (samples > 0) {
    return samples;
  }
  const listings = Math.max(0, Math.trunc(numberValue(source.listings)));
  if (listings > 0) {
    return listings;
  }
  return Math.max(0, Math.trunc(numberValue(source.soldQty ?? source.sold_qty)));
}

function uniqueOrdered(values, order) {
  const seen = new Set();
  for (const value of values) {
    const key = String(value || '').trim();
    if (key) {
      seen.add(key);
    }
  }
  const ranked = order.filter((key) => seen.has(key));
  const rest = [...seen].filter((key) => !order.includes(key)).sort((left, right) => left.localeCompare(right));
  return [...ranked, ...rest];
}

export function uniqueFlags(values = []) {
  const seen = new Set();
  for (const value of values) {
    if (value === true || value === false) {
      seen.add(value);
      continue;
    }
    const text = String(value ?? '').trim().toLowerCase();
    if (['true', 't', '1', 'yes'].includes(text)) {
      seen.add(true);
    } else if (['false', 'f', '0', 'no'].includes(text)) {
      seen.add(false);
    }
  }
  return [false, true].filter((flag) => seen.has(flag));
}

function medianOf(values) {
  const list = values.map(Number).filter((n) => Number.isFinite(n) && n > 0).sort((a, b) => a - b);
  if (!list.length) {
    return 0;
  }
  const mid = Math.floor((list.length - 1) / 2);
  if (list.length % 2) {
    return list[mid];
  }
  return (list[mid] + list[mid + 1]) / 2;
}

function strictFlagValue(value) {
  if (value === true || value === '1' || value === 'true') {
    return true;
  }
  if (value === false || value === '0' || value === 'false') {
    return false;
  }
  return null;
}

function rowFlag(row, key) {
  const value = key === 'firstEdition' ? (row.firstEdition ?? row.first_edition) : row[key];
  return strictFlagValue(value) === true;
}

export function soldSlicePayload(slice = {}) {
  return {
    condition: String(slice.condition || '').trim(),
    language: String(slice.language || '').trim().toUpperCase(),
    reverse: strictFlagValue(slice.reverse),
    firstEdition: strictFlagValue(slice.firstEdition),
    graded: strictFlagValue(slice.graded),
  };
}

export function rowMatchesSoldSlice(row, slice = {}, omit = '') {
  const flags = soldSlicePayload(slice);
  if (omit !== 'condition' && flags.condition && String(row.condition || '') !== flags.condition) {
    return false;
  }
  if (omit !== 'language' && flags.language && String(row.language || '').toUpperCase() !== flags.language) {
    return false;
  }
  if (omit !== 'reverse' && flags.reverse !== null && rowFlag(row, 'reverse') !== flags.reverse) {
    return false;
  }
  if (
    omit !== 'firstEdition'
    && flags.firstEdition !== null
    && rowFlag(row, 'firstEdition') !== flags.firstEdition
  ) {
    return false;
  }
  if (omit !== 'graded' && flags.graded !== null && rowFlag(row, 'graded') !== flags.graded) {
    return false;
  }
  return true;
}

export function buildSalesFilters(rows = [], slice = {}) {
  const list = Array.isArray(rows) ? rows : [];
  const facet = (omit) => list.filter((row) => rowMatchesSoldSlice(row, slice, omit));
  return {
    conditions: uniqueOrdered(facet('condition').map((row) => row.condition), SOLD_CONDITION_ORDER),
    languages: uniqueOrdered(facet('language').map((row) => row.language), SOLD_LANGUAGE_ORDER),
    reverse: uniqueFlags(facet('reverse').map((row) => row.reverse)),
    firstEdition: uniqueFlags(facet('firstEdition').map((row) => row.firstEdition ?? row.first_edition)),
    graded: uniqueFlags(facet('graded').map((row) => row.graded)),
  };
}

export function mergeSoldDailyRows(rows = []) {
  const byDay = new Map();
  for (const row of rows || []) {
    const day = dayKey(row.day);
    if (!day) {
      continue;
    }
    const bucket = byDay.get(day) || [];
    bucket.push(row);
    byDay.set(day, bucket);
  }
  return [...byDay.entries()].map(([day, slices]) => {
    const prices = [];
    const comments = [];
    let minPkn = Infinity;
    let maxPkn = 0;
    let soldQty = 0;
    let listings = 0;
    let sampleCount = 0;
    for (const slice of slices) {
      const median = numberValue(slice.medianPkn ?? slice.median_pkn);
      const qty = Math.max(1, Math.trunc(numberValue(slice.soldQty ?? slice.sold_qty, 1)));
      for (let i = 0; i < qty; i += 1) {
        prices.push(median);
      }
      minPkn = Math.min(minPkn, numberValue(slice.minPkn ?? slice.min_pkn, median));
      maxPkn = Math.max(maxPkn, numberValue(slice.maxPkn ?? slice.max_pkn, median));
      soldQty += Math.max(0, Math.trunc(numberValue(slice.soldQty ?? slice.sold_qty)));
      listings += Math.max(0, Math.trunc(numberValue(slice.listings)));
      sampleCount += sampleCountOf(slice);
      comments.push(...commentList(slice.comments ?? slice.graded_comments));
    }
    return {
      day,
      medianPkn: slices.length === 1 ? numberValue(slices[0].medianPkn ?? slices[0].median_pkn) : medianOf(prices),
      minPkn: minPkn === Infinity ? 0 : minPkn,
      maxPkn,
      soldQty,
      listings,
      sampleCount: sampleCount || listings,
      comments: commentList(comments),
    };
  });
}

function shiftDay(day, delta) {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(String(day || ''));
  if (!match) return '';
  const date = new Date(Date.UTC(Number(match[1]), Number(match[2]) - 1, Number(match[3])));
  date.setUTCDate(date.getUTCDate() + Number(delta || 0));
  return date.toISOString().slice(0, 10);
}

/** A vanished listing is a sale only after it has stayed gone for 3 days. */
export const SOLD_CHANGE_DAYS = 3;

/**
 * The sold change of one day against the day `span` days before it, with the two
 * days it was measured between. `fromDay`/`toDay` are what a caller needs to say
 * how old the newest of them is: a change of `-8.3% · 3 days` reads as "over the
 * last three days" when it is really the step between two dated sales. `gapDays`
 * is that step — the distance between the two sales, not the look-back `span`.
 */
export function soldChangeSpan(days, span = SOLD_CHANGE_DAYS) {
  const rows = Array.isArray(days) ? days : [];
  if (rows.length < 2) return null;
  const latest = rows[rows.length - 1];
  const cutoff = shiftDay(latest.day, -span);
  if (!cutoff) return null;
  let previous = null;
  for (const row of rows) {
    if (row.day <= cutoff) previous = row;
    else break;
  }
  if (!previous || !(previous.medianPkn > 0) || !(latest.medianPkn > 0)) return null;
  const distance = (Date.parse(`${latest.day}T00:00:00Z`) - Date.parse(`${previous.day}T00:00:00Z`)) / 86400000;
  const gapDays = Number.isFinite(distance) ? Math.max(0, Math.round(distance)) : 0;
  return {
    pct: Number(((latest.medianPkn - previous.medianPkn) / previous.medianPkn).toFixed(6)),
    fromDay: previous.day,
    toDay: latest.day,
    gapDays,
  };
}

export function buildSalesSeries(dayRows = []) {
  const days = (Array.isArray(dayRows) ? dayRows : [])
    .map((row) => ({
      day: dayKey(row.day),
      medianPkn: roundPkn(row.medianPkn ?? row.median_pkn),
      minPkn: roundPkn(row.minPkn ?? row.min_pkn),
      maxPkn: roundPkn(row.maxPkn ?? row.max_pkn),
      soldQty: Math.max(0, Math.trunc(numberValue(row.soldQty ?? row.sold_qty))),
      listings: Math.max(0, Math.trunc(numberValue(row.listings))),
      sampleCount: sampleCountOf(row),
      comments: commentList(row.comments),
    }))
    .filter((row) => row.day && row.medianPkn > 0)
    .sort((left, right) => left.day.localeCompare(right.day));
  const change = soldChangeSpan(days);
  return {
    days,
    sampleCount: days.reduce((sum, row) => sum + row.sampleCount, 0),
    soldQty: days.reduce((sum, row) => sum + row.soldQty, 0),
    change24hPct: change?.pct ?? null,
    change,
    firstDay: days[0]?.day || null,
    lastDay: days[days.length - 1]?.day || null,
    lastMedianPkn: days[days.length - 1]?.medianPkn || null,
  };
}

export function sharedSoldTraits(rows = []) {
  const list = Array.isArray(rows) ? rows : [];
  if (!list.length) {
    return null;
  }
  const conditions = uniqueOrdered(list.map((row) => row.condition), SOLD_CONDITION_ORDER);
  const languages = uniqueOrdered(list.map((row) => row.language), SOLD_LANGUAGE_ORDER);
  const reverse = uniqueFlags(list.map((row) => row.reverse));
  const firstEdition = uniqueFlags(list.map((row) => row.firstEdition ?? row.first_edition));
  const graded = uniqueFlags(list.map((row) => row.graded));
  return {
    condition: conditions.length === 1 ? conditions[0] : '',
    language: languages.length === 1 ? languages[0] : '',
    reverse: reverse.length === 1 && reverse[0] === true,
    firstEdition: firstEdition.length === 1 && firstEdition[0] === true,
    graded: graded.length === 1 && graded[0] === true,
  };
}

export function nationalitySoldSlices(slices, nationality) {
  const list = Array.isArray(slices) ? slices : [];
  if (!usesAsianCardLanguages(nationality)) {
    return list;
  }
  return list.filter((row) => ASIAN_CARD_LANGS.includes(String(row.language || '').toUpperCase()));
}

/** A combination has to have sold inside this window to open the desk on it. */
export const SOLD_RECENT_DAYS = 30;

/**
 * The parts of a sold combination, the one worth changing first standing first:
 * the foil toggle, then the language, then the grade. First edition and graded
 * come last because most games never sell them.
 */
const SOLD_OPENING_PARTS = ['reverse', 'language', 'condition', 'firstEdition', 'graded'];

function soldFacetParts(row = {}) {
  const source = row || {};
  return {
    condition: String(source.condition || '').trim(),
    language: String(source.language || '').trim().toUpperCase(),
    reverse: rowFlag(source, 'reverse'),
    firstEdition: rowFlag(source, 'firstEdition'),
    graded: rowFlag(source, 'graded'),
  };
}

/**
 * The combination the desk should open on when its usual one has not sold
 * lately. A card whose sold days are keyed on a facet the desk does not open on
 * (a printing that only sells foil since the label reached its listings) would
 * otherwise plot a line that stops months ago and price itself from that last
 * dead day.
 *
 * `null` when there is nothing to move: `picked` says the visitor named a
 * combination, the usual one has a sold day in the last `recentDays` itself, or
 * no combination has. Otherwise the combination whose newest sold day is inside
 * the window and that differs from `opening` in the fewest parts, a part earlier
 * in SOLD_OPENING_PARTS winning over one later, and the newer sold day winning
 * between equals. Its own facet parts, ready for the desk to pick, plus `day`.
 */
export function soldOpeningFacet(slices, opening, today = '', {
  recentDays = SOLD_RECENT_DAYS,
  nationality = '',
  picked = false,
} = {}) {
  if (picked) return null;
  const wanted = soldFacetParts(opening || {});
  const windowDays = Math.max(0, Math.trunc(numberValue(recentDays, SOLD_RECENT_DAYS)));
  const from = shiftDay(dayKey(today) || dayKey(new Date()), -windowDays);
  if (!from || !wanted.condition || !wanted.language) return null;

  const newest = new Map();
  for (const row of nationalitySoldSlices(slices, nationality)) {
    const day = dayKey(row?.day);
    // The same day the graph would plot: dated, priced, inside the window.
    if (!day || day < from || !(numberValue(row?.medianPkn ?? row?.median_pkn) > 0)) continue;
    const facet = soldFacetParts(row);
    if (!facet.condition || !facet.language) continue;
    const key = SOLD_OPENING_PARTS.map((part) => String(facet[part])).join('|');
    const seen = newest.get(key);
    if (seen) {
      if (day > seen.day) seen.day = day;
      continue;
    }
    newest.set(key, { ...facet, day });
  }

  let best = null;
  for (const candidate of newest.values()) {
    let count = 0;
    let rank = 0;
    SOLD_OPENING_PARTS.forEach((part, index) => {
      if (candidate[part] === wanted[part]) return;
      count += 1;
      // A part that stands earlier in the order is the smaller move, so it
      // outweighs all the parts that stand later together.
      rank += 1 << (SOLD_OPENING_PARTS.length - index);
    });
    // The usual combination sells on its own: the desk opens on it as always.
    if (!count) return null;
    // Fewer parts first; within them the change that touches the part standing
    // earlier in SOLD_OPENING_PARTS; then the newer sold day.
    const worseCount = best && count > best.count;
    const worsePart = best && count === best.count && rank < best.rank;
    const olderDay = best && count === best.count && rank === best.rank && candidate.day <= best.day;
    if (worseCount || worsePart || olderDay) continue;
    best = { ...candidate, rank, count };
  }
  if (!best) return null;
  return {
    condition: best.condition,
    language: best.language,
    reverse: best.reverse,
    firstEdition: best.firstEdition,
    graded: best.graded,
    day: best.day,
  };
}

/**
 * Strict foil flags for the desk graph: an unselected chip plots standard
 * copies only (reverse / 1st Ed. / Graded excluded), a pressed chip plots that
 * variant only. A printing that never sold the standard variant snaps the chip
 * back on so its graph is not blanked by the stricter default.
 */
function strictFlagState(rows, wanted) {
  const effective = {};
  for (const key of ['reverse', 'firstEdition', 'graded']) {
    const on = rows.some((row) => rowFlag(row, key));
    const off = rows.some((row) => !rowFlag(row, key));
    if (wanted[key] === true) {
      effective[key] = on;
    } else {
      effective[key] = !off && on;
    }
  }
  return effective;
}

function flagVariants(rows, key) {
  const seen = new Set();
  for (const row of rows) {
    seen.add(rowFlag(row, key));
  }
  return [false, true].filter((value) => seen.has(value));
}

function soldGraphSliceState(slices, {
  nationality,
  language = '',
  condition = '',
  reverse = false,
  firstEdition = false,
  graded = false,
} = {}) {
  const scoped = nationalitySoldSlices(slices, nationality);
  const flags = strictFlagState(scoped, { reverse, firstEdition, graded });
  const flagged = scoped.filter((row) => rowMatchesSoldSlice(row, flags));
  const filters = buildSalesFilters(flagged.length ? flagged : scoped);
  const next = {
    language: cardLanguageQuery(nationality, filters.languages, language),
    condition: soldFilterValue(filters.conditions, condition),
    ...flags,
  };
  return {
    filters,
    filtered: scoped.filter((row) => rowMatchesSoldSlice(row, next)),
    flags,
    // Chip visibility is printing-wide, not scoped to the current foil combo.
    chips: {
      reverse: flagVariants(scoped, 'reverse').includes(true),
      firstEdition: flagVariants(scoped, 'firstEdition').includes(true),
      graded: flagVariants(scoped, 'graded').includes(true),
    },
  };
}

/** Traits to apply when the user clicks a plotted day in the current graph slice. */
export function soldTraitsForGraphDay(slices, slice = {}, day) {
  const want = dayKey(day);
  if (!want) {
    return null;
  }
  const { filtered } = soldGraphSliceState(slices, slice);
  return sharedSoldTraits(filtered.filter((row) => dayKey(row.day) === want));
}

/** Series + faceted menus from the cached card slices. */
export function soldGraphView(slices, slice = {}) {
  const { filters, filtered, flags, chips } = soldGraphSliceState(slices, slice);
  return {
    series: buildSalesSeries(mergeSoldDailyRows(filtered)),
    filters,
    flags,
    chips,
  };
}

/**
 * Everything the graph reads off one sold slice, reduced the way the plot
 * reduces it: two slices with the same signature draw the same line. The flags
 * are read the way the facet menus read them, `first_edition` included.
 */
function soldSliceSignature(slice) {
  const row = slice && typeof slice === 'object' ? slice : {};
  const median = numberValue(row.medianPkn ?? row.median_pkn);
  return JSON.stringify([
    dayKey(row.day),
    String(row.condition || '').trim(),
    String(row.language || '').trim().toUpperCase(),
    strictFlagValue(row.reverse),
    strictFlagValue(row.firstEdition ?? row.first_edition),
    strictFlagValue(row.graded),
    roundPkn(median),
    roundPkn(numberValue(row.minPkn ?? row.min_pkn, median)),
    roundPkn(numberValue(row.maxPkn ?? row.max_pkn, median)),
    Math.max(0, Math.trunc(numberValue(row.soldQty ?? row.sold_qty))),
    Math.max(0, Math.trunc(numberValue(row.listings))),
    sampleCountOf(row),
    commentList(row.comments ?? row.graded_comments),
  ]);
}

/**
 * Whether an arriving sold answer plots exactly what is already drawn: the same
 * slices, in any order, under either spelling of the API's keys. A repeat read
 * of an unchanged card is the common case, and a fresh array for it is a full
 * SVG re-plot for nothing.
 */
export function sameSoldSlices(drawn, next) {
  if (drawn === next) {
    return true;
  }
  if (!Array.isArray(drawn) || !Array.isArray(next) || drawn.length !== next.length) {
    return false;
  }
  if (!drawn.length) {
    return true;
  }
  const known = drawn.map(soldSliceSignature).sort();
  return next.map(soldSliceSignature).sort().every((signature, i) => signature === known[i]);
}
