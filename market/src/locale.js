import {
  effectivePrintBucket,
  printBucket as canonicalPrintBucket,
} from './print-bucket.js';
import { filterSuggestByPrintLang, rowPrintBucket } from './print-filter.js';
import {
  gamePrintConfig,
  printOptionMeta,
  printOptionsForGame,
} from './print-config.js';
import { game as activeGame } from './game.js';

const KEY = 'pokoin.searchLanguage';

/** The game the visitor is browsing, without making this module depend on the router. */
function activeGameId() {
  return activeGame()?.id || '';
}

/** TCG search languages. Flags: HatScripts/circle-flags (MIT), vendored in public/flags. */
/** `native` is how the language names itself; the title-language menu shows it. */
export const SEARCH_LANGS = [
  { code: 'en', label: 'English', native: 'English' },
  { code: 'it', label: 'Italiano', native: 'Italiano' },
  { code: 'fr', label: 'Français', native: 'Français' },
  { code: 'de', label: 'Deutsch', native: 'Deutsch' },
  { code: 'es', label: 'Español', native: 'Español' },
  { code: 'jp', label: 'Japanese', native: '日本語' },
  { code: 'pt', label: 'Português', native: 'Português' },
  { code: 'nl', label: 'Nederlands', native: 'Nederlands' },
  { code: 'pl', label: 'Polski', native: 'Polski' },
  { code: 'ru', label: 'Russian', native: 'Русский' },
  { code: 'ko', label: 'Korean', native: '한국어' },
  { code: 'zh', label: 'Chinese (Simplified)', native: '简体中文' },
  { code: 'zht', label: 'Chinese (Traditional)', native: '繁體中文' },
  { code: 'id', label: 'Indonesia', native: 'Bahasa Indonesia' },
  { code: 'th', label: 'Thai', native: 'ไทย' },
  { code: 'vi', label: 'Vietnamese', native: 'Tiếng Việt' },
];

const CODES = new Set(SEARCH_LANGS.map((row) => row.code));
/** Print-region flags that are not TCG search langs. */
const PRINT_FLAG_CODES = new Set(['jp', 'zh', 'eu', 'us', 'euus', 'jpko', 'idth']);
/** Western combined mark is SVG; EU-only print uses the PNG raster. */
const FLAG_FILE = {
  eu: 'eu.png',
  us: 'us.svg',
  euus: 'euus.svg',
  jpko: 'jpko.svg',
  idth: 'idth.svg',
};
export const SEARCH_LANG_RE = 'en|it|fr|de|es|jp|pt|nl|pl|ru|ko|zht|zh|id|th|vi';
const CATALOG_PATH = new RegExp(`^(/marketplace/)(${SEARCH_LANG_RE})(/(?:cards|artists|users)/)`);

const listeners = new Set();
let current = readStored();

function readStored() {
  try {
    const stored = localStorage.getItem(KEY);
    if (CODES.has(stored)) {
      return stored;
    }
  } catch {
    /* private mode */
  }
  return 'en';
}

function emit() {
  listeners.forEach((fn) => fn());
}

export function isSearchLang(code) {
  return CODES.has(String(code || '').toLowerCase());
}

export function getSearchLang() {
  return current;
}

export function setSearchLang(code) {
  const next = isSearchLang(code) ? String(code).toLowerCase() : 'en';
  if (next === current) {
    return current;
  }
  current = next;
  try {
    localStorage.setItem(KEY, next);
  } catch {
    /* private mode */
  }
  emit();
  // Language is a strong search-universe signal — warm before the next keystroke.
  import('./search-warmup.js')
    .then(({ warmupSearchUniverse }) => warmupSearchUniverse({
      lang: current,
      printLang: getPrintLang(),
    }))
    .catch(() => {});
  return current;
}

export function subscribeSearchLang(fn) {
  listeners.add(fn);
  return () => listeners.delete(fn);
}

export function searchLangFromPath(pathname) {
  const match = String(pathname || '').match(new RegExp(`^/marketplace/(${SEARCH_LANG_RE})(?:/|$)`));
  return match ? match[1] : '';
}

export function rewriteCatalogLang(pathname, nextLang) {
  const next = isSearchLang(nextLang) ? String(nextLang).toLowerCase() : 'en';
  const path = String(pathname || '');
  if (!CATALOG_PATH.test(path)) {
    return path;
  }
  return path.replace(CATALOG_PATH, `$1${next}$3`);
}

/** True when public/flags has an image for this code (flagSrc paints 'en' otherwise). */
export function hasFlagFile(code) {
  const raw = String(code || '').toLowerCase();
  return Boolean(raw) && (isSearchLang(raw) || PRINT_FLAG_CODES.has(raw));
}

export function flagSrc(code) {
  const raw = String(code || '').toLowerCase();
  const lang = hasFlagFile(raw) ? raw : 'en';
  const base = (typeof import.meta !== 'undefined' && import.meta.env && import.meta.env.BASE_URL) || '/';
  const file = FLAG_FILE[lang] || `${lang}.svg`;
  return `${base}flags/${file}`;
}

/** Print flag from `pokoin_pokemon_expansions.nationality`.
 * Japanese → JP+KO (`jpko.svg`), Korean → Taegeukgi (`ko.svg`), Chinese → CN
 * (`zh.svg`), western → US+EU (`euus.svg`), Indonesian → `id.svg`, Thai →
 * `th.svg`, mixed ID+TH → `idth.svg`, French → `fr.svg`, German → `de.svg`,
 * American → `us.svg`. `jp.svg` stays the title-language chip. EU-only print
 * is `eu.png`. Product: none. Used on search-suggest (desktop: left of
 * `.suggest-art`; phone: overlay on that crop), the set desk title
 * (left of `h1.page-title`), Sets / Era catalog tiles
 * (left of `.set-guide-card` name), and artist-desk print chips
 * (`ARTIST_PRINT_FLAGS`: euus / jpko / zh / id; Korean print sits on jpko). */
export function printFlagFromNationality(nationality) {
  const value = String(nationality || '').trim().toLowerCase();
  if (value === 'japanese') {
    return { code: 'jpko', label: 'Japanese print' };
  }
  if (value === 'chinese') {
    return { code: 'zh', label: 'Chinese print' };
  }
  if (value === 'korean') {
    return { code: 'ko', label: 'Korean print' };
  }
  if (value === 'european' || value === 'eu') {
    return { code: 'eu', label: 'European print' };
  }
  if (value === 'american' || value === 'us') {
    return { code: 'us', label: 'English print' };
  }
  if (value === 'western') {
    return { code: 'euus', label: 'Western print' };
  }
  if (value === 'indonesian') {
    return { code: 'id', label: 'Indonesian print' };
  }
  if (value === 'thai') {
    return { code: 'th', label: 'Thai print' };
  }
  if (value === 'idth') {
    return { code: 'idth', label: 'Indonesian / Thai print' };
  }
  if (value === 'french' || value === 'fr') {
    return { code: 'fr', label: 'French print' };
  }
  if (value === 'german' || value === 'de') {
    return { code: 'de', label: 'German print' };
  }
  return null;
}

/** TCG listing / sold-graph languages that belong on JP/KO print lines. */
export const ASIAN_CARD_LANGS = ['JP', 'KO', 'ZH', 'ZHT', 'ID', 'TH', 'VI'];

export function usesAsianCardLanguages(nationality) {
  const value = String(nationality || '').trim().toLowerCase();
  return value === 'japanese' || value === 'korean';
}

export function defaultCardLanguage(nationality) {
  const value = String(nationality || '').trim().toLowerCase();
  if (value === 'japanese') {
    return 'JP';
  }
  if (value === 'korean') {
    return 'KO';
  }
  if (value === 'chinese') {
    return 'ZH';
  }
  if (value === 'indonesian' || value === 'idth') {
    return 'ID';
  }
  if (value === 'thai') {
    return 'TH';
  }
  if (value === 'french' || value === 'fr') {
    return 'FR';
  }
  if (value === 'german' || value === 'de') {
    return 'DE';
  }
  return 'EN';
}

export function languagesForNationality(nationality, languages = []) {
  const list = [...new Set(
    (languages || []).map((code) => String(code || '').trim().toUpperCase()).filter(Boolean),
  )];
  if (!usesAsianCardLanguages(nationality)) {
    return list;
  }
  return list.filter((code) => ASIAN_CARD_LANGS.includes(code));
}

/** Sold-graph / listings language param. JP sets fetch JP, not mixed EN+JP All. */
export function cardLanguageQuery(nationality, languages, selected) {
  const allowed = languagesForNationality(nationality, languages);
  const want = String(selected || '').trim().toUpperCase();
  if (allowed.length === 1) {
    return allowed[0];
  }
  if (want && allowed.includes(want)) {
    return want;
  }
  if (!allowed.length && usesAsianCardLanguages(nationality)) {
    return defaultCardLanguage(nationality);
  }
  return '';
}

export function langMeta(code) {
  return SEARCH_LANGS.find((row) => row.code === code) || SEARCH_LANGS[0];
}

/** Card print filter. Korean is the Japanese print (jpko), not its own option.
 * Pokémon's options, and the only game that has always had them: every older
 * page, test and stored value reads through this list. `print-config.js` is the
 * table of which other games get a chip and under which names. */
export const PRINT_LANGS = printOptionsForGame('pokemon');

const printListeners = new Set();
/** One entry per game that has read or written its chip, so a switch does not
 * touch localStorage again on every render. */
const printCache = new Map();

/** Omitted means the game the visitor is browsing: the chip they can see. */
function printGameId(gameId) {
  const explicit = String(gameId || '').trim();
  if (explicit) return explicit;
  try {
    return activeGameId() || 'pokemon';
  } catch {
    return 'pokemon';
  }
}

/** Stored code, or the game's own first option. A game with no chip is 'all'. */
function readStoredPrint(gameId) {
  const options = printOptionsForGame(gameId);
  if (!options.length) return 'all';
  try {
    const stored = localStorage.getItem(gamePrintConfig(gameId).storageKey);
    // Legacy chips wrote `korean`, which sits on the Japanese print (jpko).
    const alias = String(stored || '').toLowerCase() === 'korean' ? 'japanese' : stored;
    return options.find((item) => item.code === stored || item.code === alias)?.code || options[0].code;
  } catch {
    /* private mode */
  }
  return options[0].code;
}

function emitPrint() {
  printListeners.forEach((fn) => fn());
}

export function getPrintLang(gameId) {
  const id = printGameId(gameId);
  const cached = printCache.get(id);
  if (cached !== undefined) return cached;
  const value = readStoredPrint(id);
  printCache.set(id, value);
  return value;
}

export function setPrintLang(code, gameId) {
  const id = printGameId(gameId);
  const options = printOptionsForGame(id);
  const want = String(code || '').trim().toLowerCase();
  const next = options.find((item) => item.code === want)?.code;
  // A game without a chip has no print to store, and an option it never
  // offered (a stale Pokémon `chinese` on a Yu-Gi-Oh! chip) is not a choice.
  if (!next) return getPrintLang(id);
  if (next === getPrintLang(id)) return next;
  printCache.set(id, next);
  try {
    localStorage.setItem(gamePrintConfig(id).storageKey, next);
  } catch {
    /* private mode */
  }
  emitPrint();
  if (id === 'pokemon') {
    // Print-family selection pre-warms that catalogue universe immediately.
    import('./search-warmup.js')
      .then(({ warmupSearchUniverse }) => warmupSearchUniverse({
        lang: getSearchLang(),
        printLang: next,
      }))
      .catch(() => {});
  }
  return next;
}

export function subscribePrintLang(fn) {
  printListeners.add(fn);
  return () => printListeners.delete(fn);
}

export function printLangMeta(code, gameId) {
  return printOptionMeta(printGameId(gameId), code);
}

/** Occidental / Japanese / Korean / Chinese buckets.
 * Empty / product / unrecognized → `unknown` (never silently western).
 * Canonical implementation: `print-bucket.js`. */
export function printBucket(nationality) {
  return canonicalPrintBucket(nationality);
}

export { effectivePrintBucket, filterSuggestByPrintLang, rowPrintBucket };

/** Artist desk: EU+US / JP+KO / CN / ID. Korean print sits on jpko. */
export const ARTIST_PRINT_FLAGS = [
  { code: 'western', flag: 'euus', label: 'Western print' },
  { code: 'japanese', flag: 'jpko', label: 'Japanese print' },
  { code: 'chinese', flag: 'zh', label: 'Chinese print' },
  { code: 'indonesian', flag: 'id', label: 'Indonesian print' },
];

export function artistPrintRegion(nationality) {
  const bucket = printBucket(nationality);
  if (bucket === 'japanese' || bucket === 'korean') return 'japanese';
  if (bucket === 'chinese') return 'chinese';
  if (bucket === 'indonesian' || bucket === 'idth') return 'indonesian';
  if (bucket === 'unknown') return 'unknown';
  return 'western';
}

// Search title language must not navigate or reload the open printing desk.
// Its identity, collector number and Western set stay tied to the public ID.
export function searchLanguageNavigationPath(pathname, language) {
  const path = String(pathname || '');
  if (/\/marketplace\/[^/]+\/cards\/\d+(?:\/[^/]+)?\/?$/.test(path) && !/\/versions\/?$/.test(path)) {
    return path;
  }
  return rewriteCatalogLang(path, language);
}
