import { knownGameId } from './game.js';
import { exclusivePrintLanguage } from './exclusive-print-language.js';
import { printBucket, printLangMatchesBucket } from './print-bucket.js';

/**
 * Which games get a print-edition chip, what it offers and where it is stored.
 * One table for the header toggle, the toolbar select, the results filters and
 * the Sets chips, so a game cannot say "OCG" in one place and "Japanese print"
 * in another. A game missing here has no chip and no filter at all.
 *
 * `mode` is where the game records an edition:
 *   `blueprint` the set or card row carries it (a nationality, or a set title
 *               like "… [OCG]"), so a row can be classified before any listing;
 *   `listing`   only the listings carry it (a Korean-only Riftbound promo), so
 *               the server answers the filter and the client never guesses one
 *               from a set name;
 *   `hybrid`    both — One Piece has regional Asian/Chinese *sets* and
 *               per-listing languages.
 *
 * `badgeLabel` is the toolbar select's own label: Yu-Gi-Oh! sells TCG/OCG as
 * regions, and "Print: OCG" reads wrong in that catalogue.
 */

/** Pokémon keeps the legacy key so a signed-in visitor's chip survives this change. */
export const PRINT_STORAGE_KEY = 'pokoin.printLanguage';

const OPTION = {
  all: { code: 'all', label: 'All prints' },
  pokemonWestern: { code: 'western', label: 'Western print', flag: 'euus', tag: 'EN' },
  english: { code: 'western', label: 'English print', flag: 'euus', tag: 'EN' },
  yugiohTcg: { code: 'western', label: 'TCG', flag: 'euus', tag: 'TCG' },
  japanese: { code: 'japanese', label: 'Japanese print', flag: 'jpko', tag: 'JP' },
  yugiohOcg: { code: 'japanese', label: 'OCG', flag: 'jpko', tag: 'OCG' },
  chinese: { code: 'chinese', label: 'Chinese print', flag: 'zh', tag: 'ZH' },
};

const CONFIG = {
  pokemon: {
    mode: 'blueprint',
    storageKey: PRINT_STORAGE_KEY,
    badgeLabel: 'Print',
    options: [OPTION.all, OPTION.pokemonWestern, OPTION.japanese, OPTION.chinese],
  },
  weiss_schwarz: {
    mode: 'blueprint',
    storageKey: `${PRINT_STORAGE_KEY}.weiss_schwarz`,
    badgeLabel: 'Print',
    options: [OPTION.all, OPTION.english, OPTION.japanese],
  },
  yugioh: {
    mode: 'blueprint',
    storageKey: `${PRINT_STORAGE_KEY}.yugioh`,
    badgeLabel: 'Region',
    options: [OPTION.all, OPTION.yugiohTcg, OPTION.yugiohOcg],
  },
  one_piece: {
    mode: 'hybrid',
    storageKey: `${PRINT_STORAGE_KEY}.one_piece`,
    badgeLabel: 'Print',
    options: [OPTION.all, OPTION.english, OPTION.japanese, OPTION.chinese],
  },
  dragon_ball_super: {
    mode: 'listing',
    storageKey: `${PRINT_STORAGE_KEY}.dragon_ball_super`,
    badgeLabel: 'Print',
    options: [OPTION.all, OPTION.english, OPTION.japanese],
  },
  riftbound: {
    mode: 'listing',
    storageKey: `${PRINT_STORAGE_KEY}.riftbound`,
    badgeLabel: 'Print',
    options: [OPTION.all, OPTION.english, OPTION.chinese],
  },
};

const CJK = /[\u3040-\u30ff\u4e00-\u9fff]/;
const ASIAN_SET = /asian|japanese|japan|\bjp\b/i;
const CHINESE_SET = /chinese|\bcn\b/i;

/** Games whose set titles do not mark an edition, so an unmarked row is mixed. */
const MIXED_WHEN_UNMARKED = new Set(['weiss_schwarz']);

/** Badge text when a bucket has no option of its own on this game. */
const BUCKET_BADGE = {
  japanese: 'JP',
  korean: 'KO',
  chinese: 'ZH',
  indonesian: 'ID',
  thai: 'TH',
};

/** The game's print-edition config, or null when the game has no print editions. */
export function gamePrintConfig(gameId) {
  const id = knownGameId(gameId) || String(gameId || '').trim().toLowerCase().replace(/[-\s]+/g, '_');
  return CONFIG[id] || null;
}

/** Dropdown options, in display order. Empty for a game with no chip. */
export function printOptionsForGame(gameId) {
  return gamePrintConfig(gameId)?.options || [];
}

/** Option for a stored code, falling back to the game's own "All prints". */
export function printOptionMeta(gameId, code) {
  const options = printOptionsForGame(gameId);
  const want = String(code || '').trim().toLowerCase();
  return options.find((item) => item.code === want) || options[0] || OPTION.all;
}

/** Chip text: the option's label without its " print" tail (`TCG`, `English`, `All`). */
export function printChipLabel(option) {
  const label = String(option?.label || '');
  return label.replace(/\s+prints?$/i, '') || label;
}

/** Listing language a print-edition code opens the card desk on, or '' when it names none. */
export function printLangToListingCode(code) {
  switch (String(code || '').trim().toLowerCase()) {
    case 'western': return 'EN';
    case 'japanese': return 'JP';
    case 'chinese': return 'ZH';
    default: return '';
  }
}

/** The set a row belongs to. A set-guide row *is* the set, so its name counts. */
function titleOf(row) {
  return String(row?.set || row?.set_name || row?.expansion_name || row?.name || '');
}

/** `one-piece` and `One Piece` are the game `one_piece`; '' stays ''. */
function configGameId(gameId) {
  return knownGameId(gameId) || String(gameId || '').trim().toLowerCase().replace(/[-\s]+/g, '_');
}

/**
 * What each game writes on a row to name an edition, beyond `nationality`.
 * Only games whose own catalogue marks editions this way are consulted: a
 * Pokémon set title says nothing (its print is the expansion's nationality), and
 * guessing on a game without a chip would invent an edition.
 */
const FROM_TITLE = {
  weiss_schwarz: (row) => (CJK.test(String(row.name || '')) ? 'japanese' : ''),
  yugioh: (row) => (/\bocg\b/i.test(titleOf(row)) ? 'japanese' : ''),
  one_piece: (row) => {
    const title = titleOf(row);
    if (CHINESE_SET.test(title)) return 'chinese';
    return ASIAN_SET.test(title) ? 'japanese' : '';
  },
  dragon_ball_super: (row) => (ASIAN_SET.test(titleOf(row)) ? 'japanese' : ''),
};

/** Games whose catalogue is western by default, so an unmarked row is too. */
const WESTERN_BY_DEFAULT = new Set(['weiss_schwarz', 'yugioh', 'one_piece', 'dragon_ball_super']);

/** Edition the row itself names — its nationality, or the game's title
 * convention — or '' when nothing on the row says. */
function evidenceBucket(row = {}, gameId = '') {
  const explicit = printBucket(row.nationality);
  if (explicit !== 'unknown') return explicit;
  if (gameId === 'riftbound') {
    // Riot prints a Korean Origins only; no set title says it, so only the
    // per-card table can name an edition here.
    const exclusive = printBucket(exclusivePrintLanguage('riftbound', row));
    return exclusive === 'unknown' ? '' : exclusive;
  }
  return FROM_TITLE[gameId]?.(row) || '';
}

/**
 * Which edition a satellite row is printed in. Its own nationality answers
 * first; the rest is the game's naming convention, since a Weiss Schwarz row
 * carries no nationality and a Yu-Gi-Oh! set title is the only place "[OCG]"
 * appears. A row nothing marks is the game's main edition — TCG, English — where
 * the catalogue is western by default, and `unknown` where it is not: Pokémon
 * prints answer through the expansion-nationality table, and a Riftbound set
 * groups editions its blueprints never name.
 */
export function inferSatellitePrintBucket(row = {}, gameId = '') {
  const id = configGameId(gameId);
  if (!gamePrintConfig(id)) return 'unknown';
  return evidenceBucket(row, id) || (WESTERN_BY_DEFAULT.has(id) ? 'western' : 'unknown');
}

/**
 * A row belongs under an edition chip when its own evidence allows it. A row
 * nothing marks stays where the game's convention puts it — except Weiss
 * Schwarz, which files English and Japanese decks of one property under a
 * single Latin set title, so its unmarked sets belong under both chips rather
 * than being claimed by one.
 *
 * Satellites only: a Pokémon row carries no edition of its own, so its chip is
 * applied by `cardsForPrint` (search-print.js) through the expansion-nationality
 * table. A `hybrid` catalogue answers `matchesRegionalPrint` below, not this rule.
 */
export function matchesGamePrint(row, code, gameId) {
  const id = configGameId(gameId);
  const config = gamePrintConfig(id);
  const want = String(code || 'all').trim().toLowerCase();
  if (!config || config.mode === 'listing' || !want || want === 'all') return true;
  const evidence = evidenceBucket(row, id);
  if (config.mode === 'hybrid') return matchesRegionalPrint(evidence, want);
  if (!evidence) return MIXED_WHEN_UNMARKED.has(id) || want === 'western';
  return printLangMatchesBucket(want, evidence);
}

/**
 * A `hybrid` catalogue — One Piece — prints its regular sets worldwide: OP-01
 * through OP-11, EB and ST exist as English, Japanese and Chinese cards off one
 * blueprint, and the database stamps all three `nationality: 'western'`. Only
 * the region-locked sets (Asian Promos, Chinese Exclusives) are one region, and
 * they are the only rows a chip may exclude. Mirrors the API's
 * OP_REGIONAL_SQL / OP_CHINESE_ONLY_SQL / OP_ASIAN_ONLY_SQL: applying the
 * blueprint rule here would wipe ~100 sets off the Japanese and Chinese chips.
 */
function matchesRegionalPrint(evidence, want) {
  if (!evidence || evidence === 'western') return true;
  if (evidence === 'chinese') return want === 'chinese';
  if (evidence === 'japanese' || evidence === 'korean') return want === 'japanese';
  return printLangMatchesBucket(want, evidence);
}

/**
 * Short edition badge for a satellite row: `OCG` on a Japanese Yu-Gi-Oh! card,
 * `ZH` on a Chinese One Piece exclusive. Null when the row is a western print
 * (the catalogue's default, so a badge would only add noise) or unclassifiable.
 */
export function printBadgeForGame(row, gameId) {
  const id = configGameId(gameId);
  const config = gamePrintConfig(id);
  if (!config) return null;
  const printed = printBucket(row?.printLanguage);
  const bucket = printed !== 'unknown' ? printed : inferSatellitePrintBucket(row, id);
  if (!bucket || bucket === 'western' || bucket === 'unknown') return null;
  const option = config.options.find((item) => item.code === bucket);
  const text = option?.tag || BUCKET_BADGE[bucket];
  return text ? { text, bucket } : null;
}
