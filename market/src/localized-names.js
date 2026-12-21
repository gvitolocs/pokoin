/**
 * Localized card names for the typeahead (title language ≠ English).
 *
 * The local name pool and the search index are English identity (D00001H):
 * a localized query (`evoli`, `glurak`, `イーブイ`, `伊布`) fuzzy-matched
 * unrelated English names (Evolution Incense, Golurk) and the server found
 * nothing. Under a non-English search language the typed name is ranked
 * against both the English pool and that language's catalog names
 * (card_name_languages, scripts/export-localized-names.sh). When a localized
 * row scores best, the name part of the query is rewritten to its English
 * name, so recall, ranking and Enter all work on the English identity while
 * rows still show the localized subtitle from the server overlay (D00001T).
 *
 * Reading a table needs the 10k-name catalog, so this file belongs to the
 * lazy typeahead engine; the card desk's plain native-title lookup lives in
 * localized-names-data.js and imports neither. English never loads a table
 * and is never rewritten.
 */

import { compactQuery } from './compact-query.js';
import {
  foldKana,
  getLocalizedEntries,
  hasLocalizedNames,
  loadLocalizedNames as loadLocalizedNamesTable,
  resetLocalizedNames as resetLocalizedNamesTable,
  setLocalizedNames as setLocalizedNamesTable,
} from './localized-names-data.js';
import { NAME_POOL, parseTypedQuery, rankNames } from './suggest-rank.js';

export { hasLocalizedNames, localizedCardName } from './localized-names-data.js';

function normLang(lang) {
  return String(lang || 'en').toLowerCase();
}

const pools = new Map();

let priors = null;
function priorOf(english) {
  if (!priors) {
    priors = new Map(NAME_POOL.map((row) => [row.compact, row.prior]));
  }
  return priors.get(compactQuery(english)) || 1;
}

/**
 * `entries` are the `[localized, english, compactLocalized]` rows of
 * localized-names-data.js. Pool rows rank like NAME_POOL rows (display = the
 * localized name, prior = the English name's printing count) and carry the
 * English name in `slug` so it survives rankNames.
 */
function buildPool(entries) {
  const rows = [];
  const exact = new Map();
  const seen = new Set();
  for (const [loc, eng, compact] of entries || []) {
    const key = `${compact}\0${eng}`;
    if (seen.has(key)) continue;
    seen.add(key);
    const row = { display: loc, compact, prior: priorOf(eng), slug: eng };
    rows.push(row);
    // One localized title can name several English blueprints (`Dracaufeu-ex`
    // is Charizard EX and Charizard ex): the most printed one answers.
    if (!exact.has(compact) || exact.get(compact).prior < row.prior) exact.set(compact, row);
  }
  return { rows, exact };
}

let englishCompacts = null;
function isEnglishName(compact) {
  englishCompacts ||= new Set(NAME_POOL.map((row) => row.compact));
  return englishCompacts.has(compact);
}

/**
 * Longest leading word span that is exactly a localized name (and not an
 * English one): `evoli sir` → `Eevee sir`, `eevee radiante` (it) → `Radiant
 * Eevee`. The words after it stay for the set / number / rarity readers.
 */
function exactSpanQuery(raw, table) {
  const words = raw.split(/\s+/).filter(Boolean);
  for (let k = words.length; k >= 1; k -= 1) {
    const compact = compactQuery(foldKana(words.slice(0, k).join(' ')));
    const row = table.exact.get(compact);
    if (row && !isEnglishName(compact)) return [row.slug, ...words.slice(k)].join(' ');
  }
  return '';
}

/** Install a table directly (tests, prewarmed data). */
export function setLocalizedNames(lang, rows) {
  const code = normLang(lang);
  pools.set(code, buildPool(setLocalizedNamesTable(code, rows)));
  englishMemo.clear();
}

/** Ranking pool built for `lang` (or `lang` needs no table at all). */
export function localizedNamesReady(lang) {
  const code = normLang(lang);
  return !hasLocalizedNames(code) || pools.has(code);
}

/** Resolves true once `lang`'s table can rank (always true for English / unknown codes). */
export function loadLocalizedNames(lang) {
  const code = normLang(lang);
  if (localizedNamesReady(code)) return Promise.resolve(true);
  return loadLocalizedNamesTable(code).then((ok) => {
    if (!ok) return false;
    pools.set(code, buildPool(getLocalizedEntries(code)));
    englishMemo.clear();
    return true;
  });
}

/** Drop the typed name words from `query` once each; what is left is set / number / rarity text. */
function remainderWords(query, nameQuery) {
  const pending = String(nameQuery || '').trim().split(/\s+/).map(compactQuery).filter(Boolean);
  const rest = [];
  for (const word of String(query || '').trim().split(/\s+/)) {
    const at = pending.indexOf(compactQuery(word));
    if (at >= 0) {
      pending.splice(at, 1);
      continue;
    }
    if (word) rest.push(word);
  }
  return rest;
}

const englishMemo = new Map();
const ENGLISH_MEMO_MAX = 64;

/**
 * The query with its localized card name rewritten to English, or '' when it
 * should be used as typed (English, table not loaded, no localized name wins).
 *
 *   englishQuery('evoli', 'fr')         → 'Eevee'
 *   englishQuery('dracaufeu ex', 'fr')  → 'Charizard ex'
 *   englishQuery('evoli sir', 'fr')     → 'Eevee sir'
 *   englishQuery('pikachu', 'fr')       → ''  (the English name wins)
 */
export function englishQuery(query, lang) {
  const code = normLang(lang);
  const table = pools.get(code);
  const raw = String(query || '').trim();
  if (code === 'en' || !table?.rows.length || !raw) return '';
  const memoKey = `${code}\0${raw}`;
  if (englishMemo.has(memoKey)) return englishMemo.get(memoKey);
  let out = exactSpanQuery(raw, table);
  const parsed = out ? null : parseTypedQuery(raw);
  const nameQuery = parsed ? String(parsed.nameQuery || raw).trim() : '';
  // Still typing or misspelt (`dracau`, `dracofeu`, `イーブ`): the same typo
  // and prefix ranking as the English pool, over this language's names.
  if (!out && compactQuery(nameQuery)) {
    const local = rankNames(foldKana(nameQuery), table.rows, { fill: 1 })[0];
    const englishRows = rankNames(nameQuery, NAME_POOL);
    const english = englishRows[0];
    const englishPrior = Math.max(0, ...englishRows
      .filter((row) => row.withinCap === true && row.distance === 0).map((row) => row.prior));
    // A localized name must be an accepted match and beat the best English
    // reading: `pikachu` / `mew` (same or English-only) stay as typed. When the
    // text already starts an English name (`char`, `dra`), English names stay
    // first-class: a localized prefix (`Charbi`, `Draco`) wins only for a more
    // printed card (`evol` → Évoli beats Evolution Incense).
    const englishPrefix = english?.withinCap === true && english.distance === 0;
    const wins = englishPrefix
      ? local?.distance === 0 && local.prior > englishPrior
      : (!english?.withinCap || local?.score > english.score);
    if (local?.withinCap === true && local.slug && wins
      && compactQuery(local.slug) !== compactQuery(nameQuery)) {
      out = [local.slug, ...remainderWords(raw, nameQuery)].join(' ');
    }
  }
  englishMemo.set(memoKey, out);
  if (englishMemo.size > ENGLISH_MEMO_MAX) englishMemo.delete(englishMemo.keys().next().value);
  return out;
}

/** Test hook. */
export function resetLocalizedNames() {
  pools.clear();
  englishMemo.clear();
  resetLocalizedNamesTable();
}
