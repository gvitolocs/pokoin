import featuredSet from './data/featured-set.json' with { type: 'json' };

/** How many set slides a non-Pokémon homepage hero rotates through. */
export const SATELLITE_PROMO_LIMIT = 5;

/**
 * Homepage super-tile slides for a satellite TCG.
 * Rows are the expansions API order (largest catalog first).
 */
export function satellitePromoBanners(rows, gameName, limit = SATELLITE_PROMO_LIMIT) {
  const series = String(gameName || '').trim();
  const cap = Math.max(1, Number(limit) || SATELLITE_PROMO_LIMIT);
  const seen = new Set();
  const slides = [];
  for (const row of rows || []) {
    const slug = String(row?.slug || '').trim();
    const title = String(row?.name || row?.expansionName || '').trim();
    if (!slug || !title || seen.has(slug)) {
      continue;
    }
    seen.add(slug);
    const count = Number(row?.cardCount || row?.catalog_card_count) || 0;
    slides.push({
      slug,
      series,
      kicker: series ? `${series} · Expansion` : 'Featured Expansion',
      title,
      lede: count > 0
        ? `${count.toLocaleString('en-US')}\u00a0cards in the catalog.`
        : 'Browse every printing in this expansion.',
      cta: 'Explore cards from this expansion',
      logoImageUrl: String(row?.logoImageUrl || row?.logo_image_url || '').trim(),
      nationality: String(row?.nationality || '').trim().toLowerCase(),
    });
    if (slides.length >= cap) {
      break;
    }
  }
  return slides;
}

const STORED_BANNERS_KEY = 'pokoin.promoBanners';

function localStore() {
  try {
    const local = globalThis.localStorage;
    return local && typeof local.getItem === 'function' ? local : null;
  } catch {
    return null;
  }
}

/**
 * The satellite slides this browser last showed for `gameId`. The hero
 * paints them in its first frame on a reload: a stage that waited for the
 * expansions read painted the rails below one row (desktop) or one slide
 * (phone) too high, then pushed them down when the slides landed.
 */
export function readStoredPromoBanners(gameId, store = localStore()) {
  try {
    const parsed = JSON.parse(store?.getItem(`${STORED_BANNERS_KEY}.${gameId}`) || 'null');
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((slide) => typeof slide?.slug === 'string' && slide.slug && typeof slide.title === 'string' && slide.title)
      .slice(0, SATELLITE_PROMO_LIMIT);
  } catch {
    return [];
  }
}

/** Keep `slides` (satellitePromoBanners) for the next visit to `gameId`. */
export function rememberPromoBanners(gameId, slides, store = localStore()) {
  try {
    store?.setItem(`${STORED_BANNERS_KEY}.${gameId}`, JSON.stringify((slides || []).slice(0, SATELLITE_PROMO_LIMIT)));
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
    return fromApi;
  }
  const slug = String(banner?.slug || '').trim();
  if (pokemon && slug) {
    return `/card-images/expansions/logos/${slug}.png`;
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
    kicker: String(config?.kicker || '').trim() || 'Newest Expansion',
    title,
    lede: String(config?.lede || '').trim() || 'Every card from the newest set, priced and ready to trade.',
    highlights: Array.isArray(config?.highlights) ? config.highlights : undefined,
    cta: 'Explore cards from this expansion',
    western: config?.western === true,
  };
}

/** Current expansions on the home promo carousel (five slides). */
export const PROMO_BANNERS = [
  featuredPromoBanner(featuredSet),
  {
    slug: 'mega-evolution',
    series: 'Mega Evolution',
    kicker: 'Mega Evolution Series',
    title: 'Mega Evolution',
    lede: 'Megas are back: Mega Gardevoir ex and Mega Lucario ex, worth three Prizes each.',
    highlights: ['Mega Gardevoir ex', 'Mega Lucario ex', 'three Prizes'],
    cta: 'Explore cards from this expansion',
    western: true,
  },
  {
    slug: 'phantasmal-flames',
    series: 'Mega Evolution',
    kicker: 'Mega Evolution Series',
    title: 'Phantasmal Flames',
    lede: 'Mega Charizard X ex burns blue: 90\u00a0damage for every Fire Energy it throws.',
    highlights: ['Mega Charizard X ex', '90\u00a0damage'],
    cta: 'Explore cards from this expansion',
    western: true,
  },
  {
    slug: 'black-bolt',
    series: 'Black & White',
    kicker: 'Black & White Era',
    title: 'Black Bolt',
    lede: 'All of Unova, split in two. Zekrom ex is the only Black White Rare on this side.',
    highlights: ['Zekrom ex', 'Black White Rare'],
    cta: 'Explore cards from this expansion',
    western: true,
  },
  {
    slug: 'white-flare',
    series: 'Black & White',
    kicker: 'Black & White Era',
    title: 'White Flare',
    lede: 'The white half of Unova, crowned by Reshiram ex and its Black White Rare.',
    highlights: ['Reshiram ex', 'Black White Rare'],
    cta: 'Explore cards from this expansion',
    western: true,
  },
];
