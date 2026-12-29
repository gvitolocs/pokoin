#!/usr/bin/env node
/**
 * Export the Pokémon TCG eras to the Rust search.
 *
 * `market/src/tcg-eras.js` is the one place that says which sets belong to an era
 * (docs/TCG_ERAS.md). A Redis document carries its set title and nothing about the
 * era, so `pokoin-search` needs the same table to answer `n black and white`. This
 * script classifies every known set title with `matchTcgEra` and writes the result,
 * already folded to words, to pokoin-rust/crates/search/src/data/tcg-eras.json.
 *
 *   node scripts/export-tcg-eras.mjs           write the file
 *   node scripts/export-tcg-eras.mjs --check   exit 1 when the file is out of date
 *
 * Run it after an edit to tcg-eras.js or a new export of suggest-sets.js.
 * market/src/tcg-eras-export.test.js fails when an edited era table was not exported.
 */
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';
import RAW_SETS from '../market/src/data/suggest-sets.js';
import { ERA_HALVES, ERA_WORDS, eraWordNeighbours } from '../market/src/suggest-rank.js';
import { TCG_ERA_ALIASES, TCG_ERA_CATALOG, matchTcgEra } from '../market/src/tcg-eras.js';

export const ERA_FILE = fileURLToPath(new URL('../pokoin-rust/crates/search/src/data/tcg-eras.json', import.meta.url));

/** Collector codes that are era aliases in suggest-rank.js but not whole ERA_WORDS there. */
const COLLECTOR_CODES = {
  hgss: 'HeartGold & SoulSilver',
  hgs: 'HeartGold & SoulSilver',
  sl: 'Call of Legends',
  col: 'Call of Legends',
  platinum: 'Platinum',
  heartgold: 'HeartGold & SoulSilver',
  soulsilver: 'HeartGold & SoulSilver',
};

/** The words RediSearch indexes for a title: it splits on ASCII punctuation and keeps accents. */
export function titleWords(title) {
  return String(title || '').normalize('NFC').toLowerCase()
    .split(/[\s!-/:-@[-`{-~]+/)
    .filter(Boolean);
}

/** `inner` as whole consecutive words of `outer`. */
export function holdsWords(outer, inner) {
  return ` ${outer} `.includes(` ${inner} `);
}

/** Phrases no shorter phrase of the same list already finds. */
function shortest(phrases) {
  const unique = [...new Set(phrases)].sort((a, b) => a.length - b.length || (a < b ? -1 : 1));
  const kept = [];
  for (const phrase of unique) {
    if (!kept.some((short) => holdsWords(phrase, short))) kept.push(phrase);
  }
  return kept.sort();
}

/** A phrase Redis can match: plain words, and not one so short it is every set's word. */
export function searchable(phrase) {
  return /^[\p{L}\p{N} ]+$/u.test(phrase) && (phrase.length >= 3 || phrase === 'xy');
}

/** Every known set title with the era the site files it under (null: no era). */
export function classifiedTitles() {
  const rows = new Map();
  for (const { display, slug } of RAW_SETS) {
    rows.set(titleWords(display).join(' '), matchTcgEra(`${slug || ''} ${display}`));
  }
  for (const era of TCG_ERA_CATALOG) {
    for (const title of [...era.en, ...era.jp, ...era.cn]) rows.set(titleWords(title).join(' '), era.id);
  }
  for (const [era, titles] of TCG_ERA_ALIASES) {
    for (const title of titles) {
      const phrase = titleWords(title).join(' ');
      if (!rows.has(phrase)) rows.set(phrase, era);
    }
  }
  return new Map([...rows].filter(([phrase]) => searchable(phrase)));
}

export function buildEras() {
  const titles = classifiedTitles();
  const neighbours = eraWordNeighbours();
  const words = { ...ERA_WORDS, ...ERA_HALVES, ...COLLECTOR_CODES };
  const eras = TCG_ERA_CATALOG.map((era) => {
    const official = shortest([...era.en, ...era.jp, ...era.cn]
      .map((title) => titleWords(title).join(' '))
      .filter((phrase) => titles.get(phrase) === era.id));
    const mine = [...titles].filter(([, id]) => id === era.id).map(([phrase]) => phrase);
    const products = shortest(mine).filter((phrase) => !official.some((short) => holdsWords(phrase, short)));
    const found = [...official, ...products];
    // Longest title wins, as in matchTcgEra: XY's `Evolutions` must not find
    // Scarlet & Violet's `Prismatic Evolutions`.
    const others = shortest([...titles]
      .filter(([phrase, id]) => id !== era.id && found.some((short) => holdsWords(phrase, short)))
      .map(([phrase]) => phrase)
      .filter((phrase) => !found.includes(phrase) && !mine.some((own) => holdsWords(own, phrase))));
    return {
      id: era.id,
      title: titleWords(era.id),
      pair: era.id.includes(' & '),
      words: Object.keys(words).filter((word) => words[word] === era.id).sort(),
      sets: official,
      products,
      not: others,
    };
  });
  const joins = {};
  for (const word of Object.keys(words).sort()) {
    const row = neighbours.get(word);
    joins[word] = { before: [...(row?.before || [])].sort(), after: [...(row?.after || [])].sort() };
  }
  return { eras, joins };
}

export function renderEras() {
  return `${JSON.stringify(buildEras(), null, 1)}\n`;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const text = renderEras();
  if (process.argv.includes('--check')) {
    if (!fs.existsSync(ERA_FILE) || fs.readFileSync(ERA_FILE, 'utf8') !== text) {
      console.error('tcg-eras.json is out of date: run node scripts/export-tcg-eras.mjs');
      process.exit(1);
    }
  } else {
    fs.mkdirSync(new URL('../pokoin-rust/crates/search/src/data/', import.meta.url), { recursive: true });
    fs.writeFileSync(ERA_FILE, text);
  }
}
