import { publicAssetSrc } from './filter-icons.js';

/**
 * Poko's one-line greeting on the sign-in page: the visitor's country (GET /api/client-country), else the browser's
 * language, else English. A flag is a file under market/public/flags or a small drawing made here.
 */
const HELLO = {
  bg: 'Здравей!', cs: 'Ahoj!', da: 'Hej!', de: 'Hallo!', el: 'Γεια!', en: 'Hi!', es: '¡Hola!', et: 'Tere!', fi: 'Hei!',
  fr: 'Salut !', ga: 'Dia duit!', hr: 'Bok!', hu: 'Szia!', is: 'Halló!', it: 'Ciao!', ja: 'やあ！', ko: '안녕!', lt: 'Labas!',
  lv: 'Sveiki!', mt: 'Bonġu!', nb: 'Hei!', nl: 'Hoi!', nn: 'Hei!', no: 'Hei!', pl: 'Cześć!', pt: 'Olá!', ro: 'Salut!',
  sk: 'Ahoj!', sl: 'Živjo!', sv: 'Hej!', th: 'สวัสดี!', uk: 'Привіт!', vi: 'Xin chào!', zh: '你好！', id: 'Halo!',
};

/** Country to language and flag. `h`/`v` are stripes, `x` is a Nordic cross (ground, cross, inner cross). */
const LAND = {
  AT: ['de', 'h', '#c8102e', '#fff', '#c8102e'], AU: ['en'], BE: ['nl', 'v', '#1a1a1a', '#ffd90c', '#ef3340'],
  BG: ['bg', 'h', '#fff', '#00966e', '#d62612'], BR: ['pt'], CA: ['en'], CH: ['de'], CN: ['zh', 'zh.svg'], CY: ['el'],
  CZ: ['cs'], DE: ['de', 'de.svg'], DK: ['da', 'x', '#c8102e', '#fff'], EE: ['et', 'h', '#0072ce', '#1a1a1a', '#fff'],
  ES: ['es', 'es.svg'], FI: ['fi', 'x', '#fff', '#002f6c'], FR: ['fr', 'fr.svg'], GB: ['en', 'en.svg'], GR: ['el'],
  HK: ['zh'], HR: ['hr'], HU: ['hu', 'h', '#ce2939', '#fff', '#477050'], ID: ['id', 'id.svg'],
  IE: ['en', 'v', '#169b62', '#fff', '#ff883e'], IS: ['is', 'x', '#02529c', '#fff', '#dc1e35'], IT: ['it', 'it.svg'],
  JP: ['ja', 'jp.svg'], KR: ['ko', 'ko.svg'], LI: ['de'], LT: ['lt', 'h', '#fdb913', '#006a44', '#c1272d'],
  LU: ['fr', 'h', '#ea141d', '#fff', '#51adda'], LV: ['lv', 'h', '#9d2235', '#9d2235', '#fff', '#9d2235', '#9d2235'],
  MO: ['zh'], MT: ['mt'], NL: ['nl', 'nl.svg'], NO: ['no', 'x', '#ba0c2f', '#fff', '#00205b'], NZ: ['en'],
  PL: ['pl', 'pl.svg'], PT: ['pt', 'pt.svg'], RO: ['ro', 'v', '#002b7f', '#fcd116', '#ce1126'],
  SE: ['sv', 'x', '#006aa7', '#fecc02'], SI: ['sl'], SK: ['sk'], TH: ['th', 'th.svg'], TW: ['zh', 'zht.svg'],
  UA: ['uk', 'h', '#0057b7', '#ffd700'], US: ['en', 'us.svg'], VN: ['vi', 'vi.svg'],
};

/** The flag beside a greeting that comes from the browser's language alone. */
const LANGUAGE_LAND = {
  bg: 'BG', da: 'DK', de: 'DE', en: 'GB', es: 'ES', et: 'EE', fi: 'FI', fr: 'FR', hu: 'HU', id: 'ID', is: 'IS', it: 'IT', ja: 'JP',
  ko: 'KR', lt: 'LT', lv: 'LV', nb: 'NO', nl: 'NL', nn: 'NO', no: 'NO', pl: 'PL', pt: 'PT', ro: 'RO', sv: 'SE', th: 'TH', uk: 'UA',
  vi: 'VN', zh: 'CN',
};

const svg = (body) => `data:image/svg+xml,${encodeURIComponent(
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 30 30">${body}</svg>`,
)}`;

function drawFlag(kind, colours) {
  if (kind === 'x') {
    const [ground, cross, inner] = colours;
    const arms = (colour, w) => `<path stroke="${colour}" stroke-width="${w}" d="M12 0v30M0 15h30"/>`;
    return svg(`<path fill="${ground}" d="M0 0h30v30H0z"/>${arms(cross, inner ? 7 : 5)}${inner ? arms(inner, 3.4) : ''}`);
  }
  const step = 30 / colours.length;
  return svg(colours.map((colour, i) => (kind === 'h'
    ? `<path fill="${colour}" d="M0 ${i * step}h30v${step + 0.1}H0z"/>`
    : `<path fill="${colour}" d="M${i * step} 0h${step + 0.1}v30H${i * step}z"/>`)).join(''));
}

/** The flag of a country as an image address, or '' when there is none to show. */
export function countryFlag(country) {
  const [, kind, ...colours] = LAND[String(country || '').trim().toUpperCase()] || [];
  if (!kind) return '';
  return kind.endsWith('.svg') ? publicAssetSrc(`flags/${kind}`) : drawFlag(kind, colours);
}

/** `{ text, lang, flag }` for the bubble. `flag` is '' when none is known. */
export function authGreeting({ country = '', language = '' } = {}) {
  const code = String(country || '').trim().toUpperCase();
  if (LAND[code]) return { text: HELLO[LAND[code][0]], lang: LAND[code][0], flag: countryFlag(code) };
  const [lang, ...rest] = String(language || '').toLowerCase().split(/[-_]/);
  if (!HELLO[lang]) return { text: HELLO.en, lang: 'en', flag: countryFlag('GB') };
  const traditional = lang === 'zh' && rest.some((part) => ['hant', 'tw', 'hk', 'mo'].includes(part));
  return { text: HELLO[lang], lang, flag: countryFlag(traditional ? 'TW' : LANGUAGE_LAND[lang]) };
}

/** A country's English name, or '' when the code says nothing. */
export function countryName(country) {
  const code = String(country || '').trim().toUpperCase();
  if (!/^[A-Z]{2}$/.test(code)) return '';
  try {
    const name = new Intl.DisplayNames(['en'], { type: 'region' }).of(code);
    return name && name !== code ? name : '';
  } catch {
    return '';
  }
}

export const GREETED_COUNTRIES = Object.keys(LAND);
