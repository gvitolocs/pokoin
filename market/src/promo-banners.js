import { withLogoCache } from './set-logos.js';
import featuredSet from './data/featured-set.json' with { type: 'json' };
import heroQuotes from './data/hero-expansion-quotes.json' with { type: 'json' };
import { GAMES } from './game.js';

/** How many set slides a homepage hero rotates through. */
export const SATELLITE_PROMO_LIMIT = 5;

const NON_MAJOR_NAME_RE = new RegExp(
  [
    '\\b(?:promos?|promotional|prerelease|pre-release|release\\s+event|weekly\\s+play',
    'box\\s+topper|tournament\\s+pack|winner\'?s?\\s+pack|championship|judge|prize\\s+cards?',
    'nexus\\s+night|organized\\s+play|treasure\\s+cup|limited\\s+pack|mcdonald\'?s|d23',
    'demo\\s+deck|demo|starter\\s+decks?|starter\\s+sets?|welcome\\s+decks?',
    'preconstructed\\s+decks?|armory\\s+decks?|blitz\\s+decks?|world\\s+championship\\s+decks?',
    'premium\\s+deck\\s+set|deck\\s+set|rune\\s+kit|trainer\\s+box|collector\'?s?\\s+selection',
    'curator\'?s?\\s+collection|beginner\\s+box|battle\\s+pack|mega-?tin|extra\\s+regulation',
    'anniversary\\s+set|happy\\s+set|variants?|art\\s+series|collectors?|secret\\s+lair',
    'the\\s+list|mystery\\s+booster|jumpstart|playtest|reprints?|reverse\\s+holo',
    'pok[eé]\\s*ball\\s+reverse|master\\s+ball\\s+reverse|alternate\\s+art|\\bocg\\b|gem\\s+pack',
    'products?|prototype|eternal|premium\\s+battle\\s+set|premium\\s+card\\s+collection',
    'twin\\s+suns|illumineer\'?s?\\s+quest|legendary\\s+.*decks?|advanced\\s+deck',
    'summer\\s+fest|edition\\s+beta|beta\\s+edition|showdown|brawl|open\\s+season',
    't1\\s+2025|project\\s+k)\\b',
  ].join('|')
    + '|^commander\\s*:|^st-?\\d+\\b|^sd-?\\d+\\b|^td-?\\d+\\b|^pb-?\\d+\\b|\\bcommander\\s+deck\\b',
  'i',
);

const NON_MAJOR_CODE_RE = /^(?:st-?\d+|sd-?\d+|td-?\d+|pb-?\d+|wcd\d+|sld.*|plist.*|pr\d*|prm.*|pre.*|jgd.*|p\d+|.*pre|.*var|.*-p|.*-m)$/i;
const PROMO_FALLBACK_RE = /\b(?:promos?|promotional|prerelease|pre-release|variants?|art\s+series|collectors?|playtest|secret\s+lair|the\s+list|prototype)\b/i;

function rowCardCount(row) {
  const n = Number(row?.cardCount ?? row?.catalog_card_count) || 0;
  return Number.isFinite(n) && n > 0 ? n : 0;
}

function rowExpansionId(row) {
  const n = Number(row?.expansionId ?? row?.expansion_id) || 0;
  return Number.isFinite(n) && n > 0 ? n : 0;
}

function rowTitle(row) {
  return String(row?.name || row?.expansionName || '').trim();
}

/**
 * Pick the latest major expansions for any TCG (ordered newest `expansionId` first).
 * Mirrors `pokoin-catalog-api::shared::hero_expansions::select_latest_major`.
 */
export function selectLatestMajorExpansions(rows, { pokemon = false, limit = SATELLITE_PROMO_LIMIT } = {}) {
  const cap = Math.max(1, Number(limit) || SATELLITE_PROMO_LIMIT);
  let pool = (rows || []).filter((row) => {
    const slug = String(row?.slug || '').trim();
    const title = rowTitle(row);
    return Boolean(slug && title && rowCardCount(row) > 0);
  });
  if (!pool.length) return [];

  if (pokemon) {
    const western = pool.filter((row) => String(row?.nationality || '').trim().toLowerCase() === 'western');
    if (western.length) pool = western;
  }

  const maxCards = pool.reduce((best, row) => Math.max(best, rowCardCount(row)), 0);
  const minMajor = maxCards >= 140 ? 80 : Math.max(25, Math.floor(maxCards * 0.45));
  const minFallback = maxCards >= 60 ? 20 : 1;

  const hasIds = pool.some((row) => rowExpansionId(row) > 0);
  const ordered = hasIds
    ? [...pool].sort((a, b) => (
      (rowExpansionId(b) - rowExpansionId(a))
      || (rowCardCount(b) - rowCardCount(a))
      || rowTitle(a).localeCompare(rowTitle(b))
    ))
    : [...pool];

  const isMajor = (row) => {
    if (rowCardCount(row) < minMajor) return false;
    if (NON_MAJOR_NAME_RE.test(rowTitle(row))) return false;
    const code = String(row?.code || '').trim();
    if (code && NON_MAJOR_CODE_RE.test(code)) return false;
    return true;
  };
  const isNonPromoSized = (row) => (
    rowCardCount(row) >= minFallback && !PROMO_FALLBACK_RE.test(rowTitle(row))
  );

  const picked = [];
  const seen = new Set();
  for (let tier = 0; tier < 3; tier += 1) {
    for (const row of ordered) {
      const slug = String(row?.slug || '').trim();
      if (!slug || seen.has(slug)) continue;
      const keep = tier === 0
        ? isMajor(row)
        : (tier === 1 ? isNonPromoSized(row) : (picked.length === 0 || rowCardCount(row) >= minFallback));
      if (!keep) continue;
      seen.add(slug);
      picked.push(row);
      if (picked.length >= cap) return picked;
    }
    if (tier === 1 && picked.length > 0) break;
  }
  return picked;
}


const GAME_ID_BY_LOOKUP = (() => {
  const map = new Map();
  for (const entry of Object.values(GAMES)) {
    const id = String(entry?.id || '').trim().toLowerCase();
    if (!id) continue;
    map.set(id, id);
    if (entry.apiGame) map.set(String(entry.apiGame).trim().toLowerCase(), id);
    if (entry.slug) map.set(String(entry.slug).trim().toLowerCase(), id);
    if (entry.name) map.set(String(entry.name).trim().toLowerCase(), id);
  }
  map.set('pokemon', 'pokemon');
  return map;
})();

function resolveGameId(gameId, gameName, pokemon) {
  const rawId = String(gameId || '').trim().toLowerCase();
  if (rawId) {
    return GAME_ID_BY_LOOKUP.get(rawId) || GAME_ID_BY_LOOKUP.get(rawId.replace(/-/g, '_')) || rawId;
  }
  if (pokemon) return 'pokemon';
  const rawName = String(gameName || '').trim().toLowerCase();
  if (rawName) {
    return GAME_ID_BY_LOOKUP.get(rawName) || GAME_ID_BY_LOOKUP.get(rawName.replace(/-/g, '_')) || '';
  }
  return '';
}

/**
 * Look up an editorial quote + highlight phrases for an expansion slide,
 * scoped by TCG so shared slugs (e.g. wave-1, promotion-cards) never collide.
 */
export function resolveHeroQuote({ gameId = '', gameName = '', pokemon = false, slug = '' } = {}) {
  const resolvedId = resolveGameId(gameId, gameName, pokemon);
  if (!resolvedId) return null;
  const slugKey = String(slug || '').trim().toLowerCase();
  const bySlug = slugKey ? heroQuotes?.games?.[resolvedId]?.[slugKey] : null;
  if (bySlug?.lede) return bySlug;
  const fallback = heroQuotes?._gameDefaults?.[resolvedId];
  return fallback?.lede ? fallback : null;
}

export const HERO_EXPANSION_QUOTES = heroQuotes;

/**
 * Homepage super-tile slides for any TCG built from the expansions API,
 * selecting the latest major expansions and enriching known curated slides.
 */
export function heroPromoBanners(
  rows,
  gameName,
  { gameId = '', pokemon = false, limit = SATELLITE_PROMO_LIMIT, curated = pokemon ? PROMO_BANNERS : [] } = {},
) {
  const series = String(gameName || '').trim();
  const curatedBySlug = new Map(
    (curated || [])
      .filter((slide) => slide?.slug)
      .map((slide) => [String(slide.slug).trim().toLowerCase(), slide]),
  );
  const cap = Math.max(1, Number(limit) || SATELLITE_PROMO_LIMIT);
  const hasIds = (rows || []).some((row) => rowExpansionId(row) > 0);
  if (pokemon && !hasIds && curated?.length) {
    return curated.slice(0, cap);
  }
  const selected = selectLatestMajorExpansions(rows, { pokemon, limit: cap });
  if (pokemon && selected.length === 0 && curated?.length) {
    return curated.slice(0, cap);
  }
  return selected.map((row) => {
    const slug = String(row?.slug || '').trim();
    const title = rowTitle(row);
    const count = rowCardCount(row);
    const match = curatedBySlug.get(slug.toLowerCase());
    const quote = match?.lede ? null : resolveHeroQuote({ gameId, gameName, pokemon, slug });
    const nationality = String(row?.nationality || '').trim().toLowerCase();
    return {
      slug,
      series: match?.series || series,
      title,
      lede: match?.lede || quote?.lede || (count > 0
        ? `${count.toLocaleString('en-US')}\u00a0cards in the catalog.`
        : 'Browse every printing in this expansion.'),
      highlights: match?.highlights || quote?.highlights,
      cta: match?.cta || 'Explore',
      logoImageUrl: String(row?.logoImageUrl || row?.logo_image_url || '').trim(),
      nationality,
      western: match?.western === true || nationality === 'western',
    };
  });
}

/**
 * Homepage super-tile slides for a satellite TCG (latest major expansions first).
 */
export function satellitePromoBanners(rows, gameName, limit = SATELLITE_PROMO_LIMIT, gameId = '') {
  return heroPromoBanners(rows, gameName, { gameId, pokemon: false, limit, curated: [] });
}

const STORED_BANNERS_PREFIX = 'pokoin.promoBanners.v4';

function localStore() {
  try {
    const local = globalThis.localStorage;
    return local && typeof local.getItem === 'function' ? local : null;
  } catch {
    return null;
  }
}

/**
 * The slides this browser last showed for `gameId`. The hero paints them in
 * its first frame on a reload so rails below never shift when the API lands.
 */
export function readStoredPromoBanners(gameId, store = localStore()) {
  try {
    const parsed = JSON.parse(store?.getItem(`${STORED_BANNERS_PREFIX}.${gameId}`) || 'null');
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((slide) => typeof slide?.slug === 'string' && slide.slug && typeof slide?.title === 'string' && slide.title)
      .slice(0, SATELLITE_PROMO_LIMIT);
  } catch {
    return [];
  }
}

/** Keep `slides` for the next visit to `gameId`. */
export function rememberPromoBanners(gameId, slides, store = localStore()) {
  try {
    store?.setItem(`${STORED_BANNERS_PREFIX}.${gameId}`, JSON.stringify((slides || []).slice(0, SATELLITE_PROMO_LIMIT)));
  } catch {
    /* quota / private mode: the next visit waits for the read */
  }
}

/** True when two slide lists show the same slides (a refresh that changes nothing). */
export function samePromoBanners(a, b) {
  return JSON.stringify(a || []) === JSON.stringify(b || []);
}

/**
 * A western wordmark already writes the expansion name, so the hero
 * does not repeat it as a text title.
 */
export function promoLogoIsName(banner) {
  if (banner?.western === true) {
    return true;
  }
  return String(banner?.nationality || '').trim().toLowerCase() === 'western';
}

/** Official set wordmark for the hero. Pokémon curated slides use the CDN path. */
export function promoLogoSrc(banner, { pokemon = false } = {}) {
  const fromApi = String(banner?.logoImageUrl || '').trim();
  if (fromApi) {
    return withLogoCache(fromApi);
  }
  const slug = String(banner?.slug || '').trim();
  if (pokemon && slug) {
    return withLogoCache(`/card-images/expansions/logos/${slug}.png`);
  }
  return '';
}

const AUTO_LEDE_HIGHLIGHT_RE = new RegExp(
  [
    '\\bMega\\s+[A-Z][A-Za-z0-9-]+(?:\\s+[A-Z0-9][A-Za-z0-9-]*){0,2}\\s+ex\\b',
    '\\b[A-Z][A-Za-z-]+\\s+ex\\b',
    '\\bBlack\\s+White\\s+Rare\\b',
    '\\bAncient\\s+Origins\\b',
    '\\b\\d[\\d,]*\\s+cards\\b',
    '\\b\\d+\\s+damage\\b',
    '\\bthree\\s+Prizes\\b',
  ].join('|'),
  'g',
);

function escapeRegex(value) {
  return String(value || '').replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/**
 * Split banner lede text into plain and highlighted segments so key Pokémon,
 * set callouts, and catalog counts stand out visually inside the hero copy.
 */
export function promoLedeSegments(lede, highlights = null) {
  const text = String(lede || '');
  if (!text) return [];
  const custom = Array.isArray(highlights)
    ? [...new Set(highlights.map((part) => String(part || '').trim()).filter(Boolean))]
      .sort((a, b) => b.length - a.length)
    : [];
  const matcher = custom.length
    ? new RegExp(custom.map(escapeRegex).join('|'), 'g')
    : new RegExp(AUTO_LEDE_HIGHLIGHT_RE.source, 'g');

  const out = [];
  let cursor = 0;
  for (const match of text.matchAll(matcher)) {
    const at = match.index ?? 0;
    const hit = match[0];
    if (!hit || at < cursor) continue;
    if (at > cursor) out.push({ text: text.slice(cursor, at), accent: false });
    out.push({ text: hit, accent: true });
    cursor = at + hit.length;
  }
  if (cursor < text.length) out.push({ text: text.slice(cursor), accent: false });
  return out.length ? out : [{ text, accent: false }];
}

/**
 * The featured-set slide. A missing lede never falls back to the CTA text:
 * the hero would print the button sentence twice.
 */
export function featuredPromoBanner(config) {
  const title = String(config?.newCardsSet || '').trim();
  return {
    slug: title.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, ''),
    series: 'Pokémon',
    title,
    lede: String(config?.lede || '').trim() || 'Every card from the newest set, priced and ready to trade.',
    highlights: Array.isArray(config?.highlights) ? config.highlights : undefined,
    cta: 'Explore',
    western: config?.western === true,
  };
}

/** Initial Pokémon fallback & curated copy enrichment for known expansions. */
export const PROMO_BANNERS = [
  featuredPromoBanner(featuredSet),
  {
    slug: 'mega-evolution',
    series: 'Mega Evolution',
    title: 'Mega Evolution',
    lede: 'Megas are back: Mega Gardevoir ex and Mega Lucario ex, worth three Prizes each.',
    highlights: ['Mega Gardevoir ex', 'Mega Lucario ex', 'three Prizes'],
    cta: 'Explore',
    western: true,
  },
  {
    slug: 'phantasmal-flames',
    series: 'Mega Evolution',
    title: 'Phantasmal Flames',
    lede: 'Mega Charizard X ex burns blue: 90\u00a0damage for every Fire Energy it throws.',
    highlights: ['Mega Charizard X ex', '90\u00a0damage'],
    cta: 'Explore',
    western: true,
  },
  {
    slug: 'black-bolt',
    series: 'Black & White',
    title: 'Black Bolt',
    lede: 'All of Unova, split in two. Zekrom ex is the only Black White Rare on this side.',
    highlights: ['Zekrom ex', 'Black White Rare'],
    cta: 'Explore',
    western: true,
  },
  {
    slug: 'white-flare',
    series: 'Black & White',
    title: 'White Flare',
    lede: 'The white half of Unova, crowned by Reshiram ex and its Black White Rare.',
    highlights: ['Reshiram ex', 'Black White Rare'],
    cta: 'Explore',
    western: true,
  },
];
