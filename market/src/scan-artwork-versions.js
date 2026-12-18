/**
 * Scan queue: CLIP same-artwork versions + listing-language print preference.
 * Source: GET /api/marketplace-version-set (pokoin_version_sets).
 *
 * Batch Defaults / row language drives the default printing:
 * western langs → western, JP/KO/ID/TH/VI → japanese|korean, ZH/ZHT → chinese.
 *
 * Scan Desk LANG select lists every language; picking an Asian code remaps the
 * expansion when a sibling exists. Card desk still restricts langs by nationality.
 */

import { printLangBadge } from './card-versions.js';
import { gameIdFromHost } from './game.js';
import { deskLanguageChips } from './listing-languages.js';
import { effectivePrintBucket } from './print-bucket.js';

function printingId(row) {
  return String(row?.id || row?.card_id || row?.cardId || '').trim();
}

function nationalityOf(row) {
  return String(row?.nationality || '').trim().toLowerCase();
}

/** Same codes as locale.ASIAN_CARD_LANGS — kept local so this module stays react-free for node:test. */
const ASIAN = new Set(['JP', 'KO', 'ZH', 'ZHT', 'ID', 'TH', 'VI']);

/** @returns {'western'|'jpko'|'chinese'} */
export function preferredPrintBucket(listingLanguage = '') {
  const lang = String(listingLanguage || '').trim().toUpperCase();
  if (lang === 'ZH' || lang === 'ZHT') return 'chinese';
  if (lang === 'JP' || lang === 'KO' || lang === 'ID' || lang === 'TH' || lang === 'VI') return 'jpko';
  return 'western';
}

/**
 * The row's own language picks the printing. The batch language is only the
 * fallback before that row has one.
 */
export function remapListingLanguage(rowLanguage = '', batchLanguage = '') {
  return String(rowLanguage || batchLanguage || 'EN').trim() || 'EN';
}

/**
 * Fields a Batch Defaults change can carry onto a card: the cards added after
 * the change take them from the defaults, and the cards already in the batch
 * only when the seller picks "apply to all cards in this batch".
 * Intentionally excluded:
 * - quantity / stack / stackSize / startPosition — capture snapshot + next scan
 * - mergeRepeats — batch rule only
 * - game — host/TCG switch, not a row column
 */
export const BATCH_ROW_FIELDS = ['language', 'condition', 'foilState', 'firstEdition', 'signed', 'altered', 'location'];

export function batchDefaultRowPatch(patch = {}) {
  const out = {};
  for (const key of BATCH_ROW_FIELDS) {
    if (Object.prototype.hasOwnProperty.call(patch, key)) out[key] = patch[key];
  }
  return out;
}

/**
 * The edits "apply to all cards in this batch" stands for: one entry per active
 * row, carrying only the fields that row does not already have, plus the
 * previous values of exactly those fields so the same rows can be sent back.
 * A field the patch does not name never leaves a row alone.
 */
export function applyToAllEdits(rows, patch = {}) {
  const wanted = batchDefaultRowPatch(patch);
  const edits = [];
  const undo = [];
  for (const row of Array.isArray(rows) ? rows : []) {
    const id = String(row?.id || '');
    if (!id || row.status !== 'active') continue;
    const change = {};
    const before = {};
    for (const [key, value] of Object.entries(wanted)) {
      if (row[key] === value) continue;
      change[key] = value;
      before[key] = row[key];
    }
    if (!Object.keys(change).length) continue;
    edits.push({ itemId: id, patch: change });
    undo.push({ itemId: id, patch: before });
  }
  return { edits, undo };
}

/**
 * A field the seller left alone in the bulk edit bar. Distinct from every value
 * a row can hold, so "set it to nothing" and "do not touch it" never read alike.
 */
export const UNCHANGED = '__unchanged__';

/** The card fields the bulk bar can set at once; `pricing` is handled apart. */
const BULK_CARD_FIELDS = ['condition', 'language', 'foilState', 'firstEdition', 'signed', 'altered', 'location'];

/** Of those, the ones the row holds as true/false. */
const BULK_FLAG_FIELDS = ['firstEdition', 'signed', 'altered'];

/**
 * A row's own pricing choice in the shape a write sends for one row — the value
 * `rowPricingPatch` returns (`solid/src/pages/scan-desk/pricing.js`): `{ groupId }`,
 * `{ strategyId }`, `{ none: true }` or null (the row follows the batch).
 */
function rowPricingChoice(row) {
  const raw = row?.pricing;
  if (raw === 'none') return { none: true };
  if (!raw || typeof raw !== 'object') return null;
  if (raw.none === true) return { none: true };
  const group = String(raw.groupId || '').trim();
  if (group) return { groupId: group };
  const strategy = String(raw.strategyId || '').trim();
  return strategy ? { strategyId: strategy } : null;
}

/** One pricing choice as a string, so equal choices written differently compare equal. */
function pricingChoiceKey(choice) {
  const value = rowPricingChoice({ pricing: choice });
  if (!value) return 'batch';
  if (value.none) return 'none';
  return value.groupId ? `group:${value.groupId}` : `strategy:${value.strategyId}`;
}

/**
 * What "apply to these cards" stands for: one patch per selected active row,
 * carrying only the fields the seller set and that row does not already have,
 * plus that row's previous values of exactly those fields so the same rows can
 * be sent back in one undo. A row with nothing to change is left out, so it is
 * neither written nor named in the undo, and a row the seller did not pick never
 * appears at all. `changedRows` are the rows the edits touch, so the bar counts
 * cards (their quantities) before the seller commits.
 *
 * `form` maps each field to `UNCHANGED` or to the value to set; booleans are
 * true or false, and `pricing` holds the per-row patch shape described above.
 * Every picked row takes the same `location` text, which is safe: the slot a
 * card sits at is not part of that string — `boxSlots`
 * (`market/src/scan-model.js`) walks the storage order and hands each row of a
 * box the position after the last one, so one box name never puts two cards in
 * one place.
 */
export function bulkEdits(rows, selectedIds, form = {}) {
  const selected = selectedIds instanceof Set ? selectedIds : new Set(selectedIds || []);
  const wanted = {};
  for (const key of BULK_CARD_FIELDS) {
    if (form[key] !== undefined && form[key] !== UNCHANGED) wanted[key] = form[key];
  }
  const wantsPricing = form.pricing !== undefined && form.pricing !== UNCHANGED;
  const snapKeys = ['stackSize', 'stack', 'startPosition'];
  const wantedSnap = {};
  for (const key of snapKeys) {
    if (form[key] !== undefined && form[key] !== UNCHANGED) {
      const n = Math.max(1, Math.min(9999, Math.trunc(Number(form[key])) || 1));
      wantedSnap[key] = n;
    }
  }
  const edits = [];
  const undo = [];
  const changedRows = [];
  for (const row of Array.isArray(rows) ? rows : []) {
    const id = String(row?.id || '');
    if (!id || row.status !== 'active' || !selected.has(id)) continue;
    const change = {};
    const before = {};
    for (const [key, value] of Object.entries(wanted)) {
      const current = BULK_FLAG_FIELDS.includes(key) ? Boolean(row[key]) : row[key];
      if (current === value) continue;
      change[key] = value;
      before[key] = current;
    }
    const snap = row.defaultsSnapshot || {};
    for (const [key, value] of Object.entries(wantedSnap)) {
      const current = Math.max(1, Math.trunc(Number(snap[key])) || 1);
      if (current === value) continue;
      change[key] = value;
      before[key] = current;
    }
    if (wantsPricing && pricingChoiceKey(row.pricing) !== pricingChoiceKey(form.pricing)) {
      change.pricing = form.pricing;
      before.pricing = rowPricingChoice(row);
    }
    if (!Object.keys(change).length) continue;
    edits.push({ itemId: id, patch: change });
    undo.push({ itemId: id, patch: before });
    changedRows.push(row);
  }
  return { edits, undo, changedRows };
}

/**
 * Hits the batch language can list. Drop the other print universe when at
 * least one hit is in-family (EN batch hides Abyss Eye beside Pitch Black).
 * A foreign card with no in-family hit keeps every candidate.
 */
export function candidatesForPrintFamily(candidates, listingLanguage = '') {
  const list = (Array.isArray(candidates) ? candidates : []).filter((row) => printingId(row));
  const bucket = preferredPrintBucket(listingLanguage);
  const inFamily = list.filter((row) => matchesPrintBucket(row, bucket));
  return inFamily.length ? inFamily : list;
}

export function matchesPrintBucket(row, bucket) {
  const n = nationalityOf(row);
  if (bucket === 'western') return n === 'western';
  if (bucket === 'jpko') return n === 'japanese' || n === 'korean';
  if (bucket === 'chinese') return n === 'chinese';
  return false;
}

function bucketRank(row, preferred) {
  const n = nationalityOf(row);
  if (preferred === 'western') {
    if (n === 'western') return 0;
    if (n === 'japanese' || n === 'korean') return 1;
    if (n === 'chinese') return 2;
    return 3;
  }
  if (preferred === 'jpko') {
    if (n === 'japanese' || n === 'korean') return 0;
    if (n === 'western') return 1;
    if (n === 'chinese') return 2;
    return 3;
  }
  if (n === 'chinese') return 0;
  if (n === 'western') return 1;
  if (n === 'japanese' || n === 'korean') return 2;
  return 3;
}

/**
 * Listing language for a printing's nationality.
 * JP Abyss Eye → JP (never EN). Western Pitch Black → EN/IT/… (never JP).
 * Unknown nationality keeps the preferred code so a just-remapped JP sibling
 * is not stomped back to EN before nationality hydrates.
 */
export function listingLanguageForPrint(nationality = '', preferred = 'EN', westernFallback = 'EN') {
  const n = String(nationality || '').trim().toLowerCase();
  const want = String(preferred || 'EN').trim().toUpperCase() || 'EN';
  const fb = String(westernFallback || 'EN').trim().toUpperCase() || 'EN';
  const nonAsianFallback = ASIAN.has(fb) ? 'EN' : fb;
  if (n === 'japanese') return 'JP';
  if (n === 'korean') return 'KO';
  if (n === 'chinese') return want === 'ZHT' ? 'ZHT' : 'ZH';
  if (n === 'indonesian') return 'ID';
  if (n === 'thai') return 'TH';
  if (!n) return want;
  if (n === 'western' || n === 'european' || n === 'american') {
    if (ASIAN.has(want)) return nonAsianFallback;
    return want;
  }
  if (ASIAN.has(want)) return nonAsianFallback;
  return want;
}

/**
 * Langs valid for a printing nationality (card desk / sell form).
 * Scan Desk does not use this — it shows the full LANGUAGES list.
 */
export function languagesForPrint(nationality = '', languages = []) {
  const list = [...new Set(
    (languages || []).map((code) => String(code || '').trim().toUpperCase()).filter(Boolean),
  )];
  const n = String(nationality || '').trim().toLowerCase();
  if (n === 'japanese') return ['JP'];
  if (n === 'korean') return ['KO'];
  if (n === 'chinese') return list.filter((code) => code === 'ZH' || code === 'ZHT');
  if (n === 'western' || !n) return list.filter((code) => !ASIAN.has(code));
  return list;
}

/** Preferred print bucket first, then the rest — stable by id. */
export function sortArtworkVersions(printings = [], listingLanguage = '') {
  const preferred = preferredPrintBucket(listingLanguage);
  return [...(printings || [])].sort((a, b) => {
    const d = bucketRank(a, preferred) - bucketRank(b, preferred);
    if (d) return d;
    return printingId(a).localeCompare(printingId(b));
  });
}

/**
 * Manual-add language → artwork remap bucket.
 * Same regions as the queue: western, japanese|korean, chinese.
 */
export function draftArtworkBucket(listingLanguage = '') {
  return preferredPrintBucket(listingLanguage);
}

/**
 * Pick the CLIP sibling that matches the row's listing language region.
 * No sibling in that region → keep the identify/current printing.
 */
export function preferArtworkPrinting(printings = [], currentId = '', listingLanguage = '') {
  const rows = Array.isArray(printings) ? printings : [];
  if (!rows.length) return null;
  const id = String(currentId || '').trim();
  const current = rows.find((row) => printingId(row) === id) || null;
  const bucket = preferredPrintBucket(listingLanguage);
  const match = rows.find((row) => matchesPrintBucket(row, bucket)) || null;
  if (match && (!current || !matchesPrintBucket(current, bucket))) return match;
  return current || rows[0];
}

/** True when the current printing already sits in the language's print region. */
export function currentMatchesLanguageBucket(printings = [], currentId = '', listingLanguage = '') {
  const id = String(currentId || '').trim();
  if (!id) return false;
  const current = (printings || []).find((row) => printingId(row) === id) || null;
  if (!current) return false;
  return matchesPrintBucket(current, preferredPrintBucket(listingLanguage));
}

/**
 * Merge CLIP same-artwork rows with exact-name catalog rows.
 * CLIP sometimes misses a JP/CN sibling that still exists under the same
 * English name (Wondrous Patch Phantasmal Flames ↔ Nihil Zero).
 */
export function mergeArtworkCandidates(...lists) {
  const byId = new Map();
  for (const list of lists) {
    for (const row of list || []) {
      const id = printingId(row);
      if (!id) continue;
      const prev = byId.get(id);
      byId.set(id, prev ? { ...prev, ...row, id, card_id: id } : { ...row, id, card_id: id });
    }
  }
  return [...byId.values()];
}

/**
 * Draft language for a printing the user picked from the add-card search.
 * Keeps the batch language when the printing exists in that language family;
 * otherwise uses the printing's own language (western EN, japanese JP,
 * korean KO, chinese ZH). No nationality data: the batch language, never a guess.
 */
export function draftLanguageForPick(card, batchLanguage = '') {
  const batch = String(batchLanguage || '').trim().toUpperCase() || 'EN';
  const nationality = effectivePrintBucket(card);
  if (nationality === 'unknown') return batch;
  const languages = deskLanguageChips({
    // The desk's own game: a Riftbound printing is not a Pokémon one.
    game: gameIdFromHost(),
    nationality,
    setName: card?.set || card?.set_name,
  });
  if (languages.includes(batch)) return batch;
  // The first chip for a Korean printing is JP, so retain its own language.
  if (nationality === 'korean') return 'KO';
  return languages[0] || batch;
}

/** Pick a CLIP sibling for the draft language, or null if this printing already matches. */
export function preferDraftArtwork(printings = [], currentId = '', listingLanguage = '') {
  const bucket = draftArtworkBucket(listingLanguage);
  if (!bucket) return null;
  const rows = Array.isArray(printings) ? printings : [];
  if (!rows.length) return null;
  const id = String(currentId || '').trim();
  const current = rows.find((row) => printingId(row) === id) || null;
  const match = rows.find((row) => matchesPrintBucket(row, bucket)) || null;
  if (match && (!current || !matchesPrintBucket(current, bucket))) return match;
  return null;
}

export function shouldRemapArtwork(printings = [], currentId = '', listingLanguage = '') {
  const preferred = preferArtworkPrinting(printings, currentId, listingLanguage);
  if (!preferred) return false;
  return printingId(preferred) !== String(currentId || '').trim();
}

/**
 * Remap when CLIP has a sibling, or when the current print is outside the
 * language bucket and exact-name candidates can fill that region.
 */
export function resolveArtworkRemap({
  clipPrintings = [],
  namePrintings = [],
  currentId = '',
  listingLanguage = '',
} = {}) {
  const clip = Array.isArray(clipPrintings) ? clipPrintings : [];
  if (shouldRemapArtwork(clip, currentId, listingLanguage)) {
    return preferArtworkPrinting(clip, currentId, listingLanguage);
  }
  if (currentMatchesLanguageBucket(clip, currentId, listingLanguage)) {
    return null;
  }
  const merged = mergeArtworkCandidates(clip, namePrintings);
  if (!shouldRemapArtwork(merged, currentId, listingLanguage)) return null;
  return preferArtworkPrinting(merged, currentId, listingLanguage);
}

/** @deprecated use preferArtworkPrinting */
export function preferWesternPrinting(printings, currentId) {
  return preferArtworkPrinting(printings, currentId, 'EN');
}

/** @deprecated use shouldRemapArtwork */
export function shouldRemapToWestern(printings, currentId) {
  return shouldRemapArtwork(printings, currentId, 'EN');
}

/** Dropdown option / full label with print badge. */
export function artworkVersionLabel(row) {
  if (!row) return '';
  const set = row.set_name || row.setName || row.set || '';
  const number = row.card_number || row.collector_number || row.collectorNumber || row.number || '';
  const base = [set, number].filter(Boolean).join(' · ');
  const badge = printLangBadge(row);
  if (badge && base) return `${badge} · ${base}`;
  return base || badge || String(row.name || printingId(row) || '');
}

/** Compact closed label for the version <select> (LANG column already has EN/JP). */
export function artworkVersionShortLabel(row) {
  if (!row) return '';
  const set = row.set_name || row.setName || row.set || '';
  const number = row.card_number || row.collector_number || row.collectorNumber || row.number || '';
  return [set, number].filter(Boolean).join(' · ') || String(row.name || printingId(row) || '');
}

export { printingId };
