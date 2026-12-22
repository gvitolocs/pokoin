/**
 * The localized card-name tables, without the ranker.
 *
 * localized-names.js layers the English name pool (suggest-rank.js) on top of
 * these rows so a French `evoli` rewrites to `Eevee`. The card desk only needs
 * the plain name lookup, so it reads from here: otherwise its chunk drags the
 * whole 10k-name catalog along for one subtitle.
 *
 * English is the catalog identity (D00001H): no table, never rewritten.
 */

import { compactQuery } from './compact-query.js';

const LOADERS = {
  de: () => import('./data/localized-names/de.js'),
  es: () => import('./data/localized-names/es.js'),
  fr: () => import('./data/localized-names/fr.js'),
  it: () => import('./data/localized-names/it.js'),
  jp: () => import('./data/localized-names/jp.js'),
  ko: () => import('./data/localized-names/ko.js'),
  pt: () => import('./data/localized-names/pt.js'),
  zh: () => import('./data/localized-names/zh.js'),
  zht: () => import('./data/localized-names/zht.js'),
};

const tables = new Map();
const indexes = new Map();
const loading = new Map();

function normLang(lang) {
  return String(lang || 'en').toLowerCase();
}

/** Hiragana → katakana, so `いーぶい` finds `イーブイ`. Other scripts unchanged. */
export function foldKana(text) {
  return String(text || '').replace(/[ぁ-ゖ]/g, (ch) => String.fromCharCode(ch.charCodeAt(0) + 0x60));
}

/**
 * `rows` are [localized, english] pairs. A row only counts when its name is
 * actually localized: `Pikachu` in every language is not a translation, and
 * folding it in would rewrite a correct English query for nothing.
 */
function localizedNameEntries(rows) {
  const entries = [];
  for (const [localized, english] of rows || []) {
    const loc = String(localized || '').trim();
    const eng = String(english || '').trim();
    const compact = compactQuery(foldKana(loc));
    if (!compact || !eng || compact === compactQuery(eng)) continue;
    entries.push([loc, eng, compact]);
  }
  return entries;
}

function buildIndex(entries) {
  const byEnglish = new Map();
  const byEnglishExact = new Map();
  for (const [loc, eng] of entries) {
    if (!byEnglishExact.has(eng)) byEnglishExact.set(eng, loc);
    const key = eng.toLowerCase();
    if (!byEnglish.has(key)) byEnglish.set(key, loc);
  }
  return { byEnglish, byEnglishExact };
}

function install(lang, rows) {
  const code = normLang(lang);
  const entries = localizedNameEntries(rows);
  tables.set(code, entries);
  indexes.set(code, buildIndex(entries));
  return entries;
}

/** Install a table directly (tests, prewarmed data). Returns its usable entries. */
export function setLocalizedNames(lang, rows) {
  return install(lang, rows);
}

/** The table's `[localized, english, compactLocalized]` entries, or null when unloaded. */
export function getLocalizedEntries(lang) {
  return tables.get(normLang(lang)) || null;
}

export function hasLocalizedNames(lang) {
  return Object.hasOwn(LOADERS, normLang(lang));
}

/** True when `lang` needs no table, or its table is already installed. */
function localizedNamesTableReady(lang) {
  const code = normLang(lang);
  return !hasLocalizedNames(code) || tables.has(code);
}

/** Resolves true once `lang`'s table is usable (always true for English / unknown codes). */
export function loadLocalizedNames(lang) {
  const code = normLang(lang);
  if (localizedNamesTableReady(code)) return Promise.resolve(true);
  if (!loading.has(code)) {
    loading.set(code, LOADERS[code]()
      .then((mod) => {
        install(code, mod.default);
        return true;
      })
      .catch(() => false)
      .finally(() => loading.delete(code)));
  }
  return loading.get(code);
}

// Kept in parity with `pokoin-rust/apps/api/src/catalog_api.rs`
// (`lookup_japanese_card_name`). Longest/most-specific prefixes first.
const JP_PREFIXES = [
  [/^tree of beginning's\s+/i, 'はじまりの樹の'],
  [/^rescue team dx's\s+/i, '救助隊DXの'],
  [/^crystal tower's\s+/i, '結晶塔の'],
  [/^team galactic's\s+/i, 'ギンガ団の'],
  [/^team rocket's\s+/i, 'ロケット団の'],
  [/^team plasma's\s+/i, 'プラズマ団の'],
  [/^team magma's\s+/i, 'マグマ団の'],
  [/^team japan's\s+/i, 'チームジャパンの'],
  [/^team aqua's\s+/i, 'アクア団の'],
  [/^mega tokyo's\s+/i, 'メガトウキョーの'],
  [/^origin forme\s+/i, 'オリジン'],
  [/^single strike\s+/i, 'いちげき'],
  [/^rapid strike\s+/i, 'れんげき'],
  [/^lt\. surge's\s+/i, 'マチスの'],
  [/^alto mare's\s+/i, 'アルトマーレの'],
  [/^hiroshima's\s+/i, 'ヒロシマの'],
  [/^pok[eé]park's\s+/i, 'ポケパークの'],
  [/^yokohama's\s+/i, 'ヨコハマの'],
  [/^kanazawa's\s+/i, 'カナザワの'],
  [/^imakuni\?'s\s+/i, 'イマクニ？の'],
  [/^giovanni's\s+/i, 'サカキの'],
  [/^larousse's\s+/i, 'ラルースの'],
  [/^lizabeth's\s+/i, 'リザベスの'],
  [/^falkner's\s+/i, 'ハヤトの'],
  [/^whitney's\s+/i, 'アカネの'],
  [/^jasmine's\s+/i, 'ミカンの'],
  [/^sabrina's\s+/i, 'ナツメの'],
  [/^cynthia's\s+/i, 'シロナの'],
  [/^fukuoka's\s+/i, 'フクオカの'],
  [/^shibuya's\s+/i, 'シブヤの'],
  [/^sapporo's\s+/i, 'サッポロの'],
  [/^phantom's\s+/i, 'ファントムの'],
  [/^rebecca's\s+/i, 'レベッカの'],
  [/^kathryn's\s+/i, 'キャスリンの'],
  [/^detective\s+/i, '名探偵'],
  [/^galarian\s+/i, 'ガラル'],
  [/^paldean\s+/i, 'パルデア'],
  [/^hisuian\s+/i, 'ヒスイ'],
  [/^shining\s+/i, 'ひかる'],
  [/^radiant\s+/i, 'かがやく'],
  [/^armored\s+/i, 'アーマード'],
  [/^surfing\s+/i, 'なみのり'],
  [/^rocket's\s+/i, 'ロケット団の'],
  [/^blaine's\s+/i, 'カツラの'],
  [/^marnie's\s+/i, 'マリィの'],
  [/^lillie's\s+/i, 'リーリエの'],
  [/^steven's\s+/i, 'ダイゴの'],
  [/^janine's\s+/i, 'アンズの'],
  [/^forina's\s+/i, 'ファウンスの'],
  [/^samiya's\s+/i, 'サミーヤの'],
  [/^butler's\s+/i, 'バトラーの'],
  [/^tohoku's\s+/i, 'トウホクの'],
  [/^ooyama's\s+/i, 'オーヤマの'],
  [/^oakley's\s+/i, 'ザンナーの'],
  [/^audrey's\s+/i, 'オードリーの'],
  [/^easter's\s+/i, 'イースターの'],
  [/^_{5,6}'s\s+/i, '＿の'],
  [/^flying\s+/i, 'そらをとぶ'],
  [/^primal\s+/i, 'ゲンシ'],
  [/^alolan\s+/i, 'アローラ'],
  [/^misty's\s+/i, 'カスミの'],
  [/^erika's\s+/i, 'エリカの'],
  [/^brock's\s+/i, 'タケシの'],
  [/^ethan's\s+/i, 'ヒビキの'],
  [/^arven's\s+/i, 'ペパーの'],
  [/^larry's\s+/i, 'アオキの'],
  [/^holon's\s+/i, 'ホロンの'],
  [/^lance's\s+/i, 'ワタルの'],
  [/^clair's\s+/i, 'イブキの'],
  [/^pryce's\s+/i, 'ヤナギの'],
  [/^morty's\s+/i, 'マツバの'],
  [/^bugsy's\s+/i, 'ツクシの'],
  [/^chuck's\s+/i, 'シジマの'],
  [/^karen's\s+/i, 'カリンの'],
  [/^bruno's\s+/i, 'シバの'],
  [/^lisia's\s+/i, 'ルチアの'],
  [/^aaron's\s+/i, 'アーロンの'],
  [/^annie's\s+/i, 'リオンの'],
  [/^ilene's\s+/i, 'アイリーンの'],
  [/^pitch's\s+/i, 'ピッチの'],
  [/^light\s+/i, 'やさしい'],
  [/^iono's\s+/i, 'ナンジャモの'],
  [/^koga's\s+/i, 'キョウの'],
  [/^will's\s+/i, 'イツキの'],
  [/^rika's\s+/i, 'チリの'],
  [/^rota's\s+/i, 'オルドランの'],
  [/^aura's\s+/i, '波導の'],
  [/^kidd's\s+/i, 'キッドの'],
  [/^rafe's\s+/i, 'リュウの'],
  [/^ross's\s+/i, 'ロスの'],
  [/^shep's\s+/i, 'シェップの'],
  [/^dark\s+/i, 'わるい'],
  [/^hop's\s+/i, 'ホップの'],
  [/^ash's\s+/i, 'サトシの'],
  [/^may's\s+/i, 'ハルカの'],
  [/^red's\s+/i, 'レッドの'],
  [/^sea's\s+/i, '海の'],
  [/^sky's\s+/i, '空の'],
  [/^sid's\s+/i, 'シドの'],
  [/^n's\s+/i, 'Nの'],
  [/^(?:mega|m)\s+/i, 'M'],
];

const JP_SUFFIX_RE = /(?:\s+|(?=-))((?:-?EX|-?GX|ex|VMAX|VSTAR|V-UNION|V|BREAK|LV\.X|Lv\.X|Prime|LEGEND|☆|Star|δ|C|G|FB|GL|E4|4))$/;

function composeJapaneseName(english, byEnglish) {
  let body = String(english || '').replace(/[\u2018\u2019\u02BC]/g, "'").trim();
  if (!body) return '';
  let prefixJa = '';
  for (const [re, ja] of JP_PREFIXES) {
    if (re.test(body)) {
      prefixJa = ja;
      body = body.replace(re, '').trim();
      break;
    }
  }
  const suffixes = [];
  for (let i = 0; i < 2; i += 1) {
    const match = body.match(JP_SUFFIX_RE);
    if (!match) break;
    suffixes.unshift(match[1].replace(/^-/, ''));
    body = body.slice(0, match.index).trim();
  }
  const baseJa = byEnglish.get(body.toLowerCase()) || '';
  if (!baseJa) return '';
  const suffixPart = suffixes.length ? ` ${suffixes.join(' ')}` : '';
  return `${prefixJa}${baseJa}${suffixPart}`;
}

/**
 * Look up the localized card name for an English catalog name once `lang`'s
 * table is loaded (e.g. `localizedCardName('Arcanine', 'jp') -> 'ウインディ'`).
 * For Japanese (`jp`), also deterministically composes common Pokémon card
 * prefixes/suffixes (`Dark Arcanine` -> `わるいウインディ`, `Hisuian Arcanine V`
 * -> `ヒスイウインディ V`) when the base species is an exact catalog match.
 */
export function localizedCardName(englishName, lang) {
  const code = normLang(lang);
  const index = indexes.get(code);
  const raw = String(englishName || '').replace(/\s+/g, ' ').trim();
  if (code === 'en' || !index?.byEnglish.size || !raw) return '';
  const direct = index.byEnglishExact?.get(raw) || index.byEnglish.get(raw.toLowerCase());
  if (direct) return direct;
  if (code === 'jp') return composeJapaneseName(raw, index.byEnglish);
  return '';
}

/** Test hook. */
export function resetLocalizedNames() {
  tables.clear();
  indexes.clear();
  loading.clear();
}
