/** HTML for Discord / Slack / X and for search-engine crawlers on card URLs.
 * SPA shell has no per-card meta; crawlers do not run React.
 */

import { realPublicCardId, rewriteLeftoverCatalogImage } from './public-card-id.js';
import { crawlableCardImage } from '../scripts/card-sitemap.mjs';
import {
  aggregateLabel,
  cardCanonicalUrl,
  productStructuredData,
  purchasableOffers,
} from '../market/src/google-commerce.js';
import { publicGamePath, tcgBrandName, knownGameId } from '../market/src/game.js';
import { currencyFromSearch, moneyFromPkn } from '../market/src/pkn.js';
import { LATEST_SET_LIMIT } from '../market/src/footer-links.js';
import { footerBlockHtml } from './footer-block.js';

export { realPublicCardId } from './public-card-id.js';

export const OG_CACHE_TTL_SEC = 3600;
export const OG_SEARCH_CACHE_TTL_SEC = 120;
/** Bump when card JSON-LD, canonical URLs, the crawlable scan URL, or the footer block change. */
export const OG_CACHE_VERSION = 'v16';
export const SITE = 'https://pokoin.com';
export const API_ORIGIN = 'https://api.pokoin.com';

/** The set rows are a bonus: the read carries the same abort timeout the hub
 * lookups use (`HUB_API_TIMEOUT_MS` in `marketplace-hub-og.js`, which cannot be
 * imported here because that module imports this one) and fails no page. */
export const FOOTER_SETS_TIMEOUT_MS = 4000;

/** How long one game's set rows answer for, without asking the API again. */
export const FOOTER_SETS_TTL_MS = 600_000;

/** UTC YYYY-MM-DD of the crawlable price snapshot (OG cache TTL is 1h). */
export function utcSnapshotDate(daysAhead = 0) {
  return new Date(Date.now() + daysAhead * 86_400_000).toISOString().slice(0, 10);
}

const BOT_RE =
  /Discordbot|Twitterbot|Slackbot|LinkedInBot|facebookexternalhit|Facebot|WhatsApp|TelegramBot|SkypeUriPreview|Pinterest|Applebot|Googlebot|Google-InspectionTool|Storebot-Google|AdsBot-Google|bingbot|Baiduspider|DuckDuckBot|Slack-ImgProxy|Embedly|Quora Link Preview|Showyoubot|outbrain|vkShare|W3C_Validator|redditbot|Iframely/i;

const SEARCH_BOT_RE =
  /Googlebot|Google-InspectionTool|Storebot-Google|AdsBot-Google|bingbot|DuckDuckBot|Baiduspider|YandexBot|Applebot/i;

const CARD_PATH_RE =
  /^\/(?:([a-z0-9-]+)\/)?marketplace\/(?:([a-z]{2}(?:-[a-z]{2})?)\/)?cards\/(\d+)(?:\/[^/?#]*)?\/?$/i;

const GAME_SLUGS = {
  'one-piece': 'one_piece',
  riftbound: 'riftbound',
  magic: 'magic',
  yugioh: 'yugioh',
  lorcana: 'lorcana',
  'flesh-and-blood': 'flesh_and_blood',
  digimon: 'digimon',
  'dragon-ball-super': 'dragon_ball_super',
  vanguard: 'vanguard',
  'star-wars': 'star_wars',
  'union-arena': 'union_arena',
  gundam: 'gundam',
  sorcery: 'sorcery',
  palworld: 'palworld',
  cyberpunk: 'cyberpunk',
  'weiss-schwarz': 'weiss_schwarz',
  'final-fantasy': 'final_fantasy',
  'force-of-will': 'force_of_will',
  'world-of-warcraft': 'world_of_warcraft',
  'battle-spirits-saga': 'battle_spirits_saga',
  'star-wars-destiny': 'star_wars_destiny',
  'dragon-born': 'dragon_born',
  'my-little-pony': 'my_little_pony',
  'the-spoils': 'the_spoils',
  'shadowverse-evolve': 'shadowverse_evolve',
  'grand-archive': 'grand_archive',
  'universus': 'universus',
  'buddyfight': 'buddyfight',
  'wixoss': 'wixoss',
  'hololive': 'hololive',
  'elestrals': 'elestrals',
  'metazoo': 'metazoo',
  'alpha-clash': 'alpha_clash',
  'rush-of-ikorr': 'rush_of_ikorr',
  'cookierun': 'cookierun',
  'godzilla': 'godzilla',
  'dragon-ball-z': 'dragon_ball_z',
  'naruto': 'naruto',
  'kryptik': 'kryptik',
  'akora': 'akora',
  'lightseekers': 'lightseekers',
  'bakugan': 'bakugan',
  'age-of-sigmar-champions': 'age_of_sigmar_champions',
  'gate-ruler': 'gate_ruler',
  'argent-saga': 'argent_saga',
  'metax': 'metax',
  'caster-chronicles': 'caster_chronicles',
  'exodus': 'exodus',
  'transformers': 'transformers',
  'munchkin': 'munchkin',
  'hellbreak': 'hellbreak',
  'chrono-clash': 'chrono_clash',
  'zombie-world-order': 'zombie_world_order',
};

export function siteOriginFromHost(hostname) {
  const host = String(hostname || '').toLowerCase().split(':')[0];
  if (host === 'onepiece.pokoin.com') {
    return 'https://onepiece.pokoin.com';
  }
  if (host === 'riftbound.pokoin.com') {
    return 'https://riftbound.pokoin.com';
  }
  return SITE;
}

export function apiGameFromHost(hostname) {
  const host = String(hostname || '').toLowerCase().split(':')[0];
  if (host === 'onepiece.pokoin.com') {
    return 'one_piece';
  }
  if (host === 'riftbound.pokoin.com') {
    return 'riftbound';
  }
  return '';
}

export function isLinkPreviewBot(userAgent, force = false) {
  if (force) {
    return true;
  }
  return BOT_RE.test(String(userAgent || ''));
}

export function isSearchEngineBot(userAgent) {
  return SEARCH_BOT_RE.test(String(userAgent || ''));
}

export function parseCardPath(pathname) {
  const match = String(pathname || '').match(CARD_PATH_RE);
  if (!match) {
    return null;
  }
  const slug = match[1] ? match[1].toLowerCase() : '';
  if (slug && slug !== 'pokemon' && !GAME_SLUGS[slug]) {
    return null;
  }
  return {
    language: (match[2] || 'en').toLowerCase(),
    cardId: realPublicCardId(match[3]),
    game: slug && slug !== 'pokemon' ? GAME_SLUGS[slug] : '',
  };
}

/**
 * `/marketplace/cards/:id/:slug` (no locale) → `/marketplace/en/cards/:id/:slug`.
 * Same path rewrite the `_redirects` rule intends. Empty when the path is not
 * that shape (id-only, `/versions`, a locale already present).
 */
export function languageLessCardRedirectPath(pathname) {
  const path = String(pathname || '').split(/[?#]/)[0];
  const match = path.match(/^\/(?:([a-z0-9-]+)\/)?marketplace\/cards\/(\d+)\/([^/?#]+)\/?$/i);
  if (!match) return '';
  const gameSlug = match[1] ? match[1].toLowerCase() : '';
  if (gameSlug && gameSlug !== 'pokemon' && !GAME_SLUGS[gameSlug]) return '';
  const prefix = gameSlug ? `/${gameSlug}` : '';
  return `${prefix}/marketplace/en/cards/${match[2]}/${match[3]}`;
}

/** True for `/[game/]marketplace/cards...` with no locale segment. */
function languageLessCardsTree(pathname) {
  let path = String(pathname || '').split(/[?#]/)[0];
  if (path.length > 1 && path.endsWith('/')) path = path.slice(0, -1);
  const parts = path.split('/').filter(Boolean);
  const firstSlug = String(parts[0] || '').toLowerCase();
  if (firstSlug && (firstSlug === 'pokemon' || GAME_SLUGS[firstSlug])) parts.shift();
  return parts[0] === 'marketplace' && String(parts[1] || '').toLowerCase() === 'cards';
}

/** Absolute redirect on the request host, query string kept. */
export function redirectLocation(url, pathname) {
  const location = new URL(url);
  location.pathname = pathname;
  location.hash = '';
  return location.toString();
}

const SATELLITE_GAME_IDS = [...new Set(Object.values(GAME_SLUGS))];

/** Card URL, including `/versions`. `parseCardPath` stays the printing path. */
export function parseCardRequest(pathname) {
  const raw = String(pathname || '').split(/[?#]/)[0];
  const versions = /\/versions$/i.test(raw.replace(/\/$/, ''));
  const stripped = versions ? raw.replace(/\/versions\/?$/i, '') : raw;
  const parsed = parseCardPath(stripped || '/');
  if (!parsed) return null;
  return { ...parsed, versions };
}

export function normalizeSitePath(pathname) {
  const raw = String(pathname || '').split(/[?#]/)[0];
  if (!raw || raw === '/') return '/';
  return raw.length > 1 && raw.endsWith('/') ? raw.slice(0, -1) : raw;
}

/** True when the printing URL includes a slug segment (not only the card id). */
export function cardPathHasSlug(pathname) {
  const parsed = parseCardRequest(pathname);
  if (!parsed) return false;
  const path = normalizeSitePath(String(pathname || '').replace(/\/versions\/?$/i, ''));
  return path.split('/').filter(Boolean).pop() !== String(parsed.cardId);
}

/** 301 when the request path is not the catalog canonical. `/versions` stays put and is noindex. */
export function cardCrawlDecision({
  requestPath,
  canonicalPath,
  versions = false,
  origin = SITE,
} = {}) {
  const canon = normalizeSitePath(canonicalPath);
  const requested = parseCardRequest(requestPath);
  const target = parseCardRequest(canon);
  if (!requested || !target || requested.cardId !== target.cardId
      || (requested.game && requested.game !== target.game)) {
    return { action: 'ok', canonicalPath: '' };
  }

  if (versions) {
    return { action: 'noindex', canonicalPath: canon, robots: 'noindex, follow' };
  }
  if (!canon.startsWith('/')) {
    return { action: 'ok', canonicalPath: canon };
  }
  const here = normalizeSitePath(requestPath);
  if (here === canon) {
    return { action: 'ok', canonicalPath: canon };
  }
  return {
    action: 'redirect',
    canonicalPath: canon,
    location: `${String(origin || SITE).replace(/\/$/, '')}${canon}`,
  };
}

export function absoluteUrl(pathOrUrl, origin = SITE) {
  const raw = String(pathOrUrl || '').trim();
  if (!raw) {
    return `${origin}/pokoin-512.png`;
  }
  if (/^https?:\/\//i.test(raw)) {
    return raw;
  }
  const path = raw.startsWith('/') ? raw : `/${raw}`;
  return `${origin.replace(/\/$/, '')}${path}`;
}

/** Scan URL Google can fetch. Empty, the site logo, and the missing-card coin are not a card photo. */
export function cardOgImageUrl(imageUrl, cardId, origin = SITE) {
  const raw = String(imageUrl || '').trim();
  if (!raw || /pokoin-512\.png(?:$|\?)/i.test(raw) || /missing-card\.webp(?:$|\?)/i.test(raw)) {
    return '';
  }
  return crawlableCardImage(absoluteUrl(
    rewriteLeftoverCatalogImage(raw, cardId),
    origin,
  ));
}

function escapeHtml(value) {
  return String(value || '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function setSlug(name) {
  return String(name || '')
    .normalize('NFKD')
    .replace(/[\u0300-\u036f]/g, '')
    .toLowerCase()
    .replace(/&/g, ' and ')
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 140);
}

function artistSlug(name) {
  return setSlug(name);
}

export function buildCardOgPayload(cardPage, {
  language = 'en',
  cardId,
  requestUrl,
  includeDescription = false,
  game = '',
} = {}) {
  const seo = cardPage?.seo || {};
  const card = cardPage?.card || {};
  const title =
    seo.title ||
    [card.name, card.set || card.set_name].filter(Boolean).join(' · ') ||
    `Card ${cardId} · Pokoin`;
  const description = includeDescription ? String(seo.description || '') : '';
  const image = cardOgImageUrl(
    seo.imageUrl ||
      card.heroImageUrl ||
      card.gridImageUrl ||
      card.imageUrl ||
      card.cdn_image_url ||
      card.tileImageUrl,
    cardId || card.id,
  );
  const rawPath =
    seo.canonicalPath ||
    cardPage?.canonicalPath ||
    card.canonicalPath ||
    `/marketplace/${language}/cards/${cardId}`;
  const path = publicGamePath(rawPath, game) || rawPath;
  const url = requestUrl || absoluteUrl(path);
  const setName = String(card.set || card.set_name || '').trim();
  const artist = String(card.artist || card.illustrator || cardPage?.artist?.name || '').trim();
  const cheapest = Array.isArray(cardPage?.cheapest) ? cardPage.cheapest[0] : cardPage?.cheapest;
  const referencePkn = Number(cheapest?.pricePkn || 0);
  const offers = purchasableOffers(cardPage?.offers || []);
  const neighbors = [
    ...(cardPage?.neighbors?.prev || []),
    ...(cardPage?.neighbors?.next || []),
  ].filter((row) => row?.id || row?.card_id);
  return {
    title,
    description,
    image,
    url,
    path,
    cardId: String(cardId || card.id || ''),
    name: card.name || '',
    setName,
    number: String(card.number || card.card_number || '').trim(),
    artist,
    language,
    pricePkn: 0,
    referencePkn: Number.isFinite(referencePkn) && referencePkn > 0 ? referencePkn : 0,
    offers,
    currency: '',
    listingId: '',
    snapshotDate: utcSnapshotDate(),
    priceValidUntil: utcSnapshotDate(7),
    setHref: setName ? `/marketplace/sets/${setSlug(setName)}` : '',
    artistHref: artist ? `/marketplace/${language}/artists/${artistSlug(artist)}` : '',
    neighbors,
    game,
  };
}

function productJsonLd(payload) {
  const card = {
    id: payload.cardId,
    name: payload.name || payload.title,
    set: payload.setName,
    number: payload.number,
    artist: payload.artist,
    canonicalPath: payload.path,
    heroImageUrl: payload.image,
    game: payload.game,
  };
  const data = productStructuredData(card, {
    offers: payload.offers,
    currency: payload.currency,
    listingId: payload.listingId,
    referencePkn: payload.referencePkn,
    origin: SITE,
    game: payload.game,
  });
  data.dateModified = payload.snapshotDate;
  if (payload.description) data.description = payload.description;
  if (data.offers && payload.priceValidUntil) {
    data.offers.priceValidUntil = payload.priceValidUntil;
  }
  return data;
}

// Google's result-thumbnail hints, strongest first: primaryImageOfPage on the
// WebPage, then image on its mainEntity, then og:image — all the same scan.
function cardPageJsonLd(payload, { url, caption }) {
  const data = productJsonLd(payload);
  if (!payload.image) return data;
  const primaryImageOfPage = {
    '@type': 'ImageObject',
    '@id': payload.image,
    url: payload.image,
    contentUrl: payload.image,
    caption,
  };
  if (data['@type'] !== 'Product') {
    // Catalog-only ItemPage is already the WebPage node.
    return { ...data, '@id': url, primaryImageOfPage };
  }
  const { '@context': context, ...product } = data;
  const productId = `${url}#product`;
  return {
    '@context': context,
    '@graph': [
      {
        '@type': 'WebPage',
        '@id': url,
        url,
        name: payload.title,
        primaryImageOfPage,
        mainEntity: { '@id': productId },
      },
      { '@id': productId, ...product, mainEntityOfPage: { '@id': url } },
    ],
  };
}

export function renderCardOgHtml(payload) {
  const title = escapeHtml(payload.title);
  const description = escapeHtml(payload.description);
  const image = escapeHtml(payload.image);
  const canonicalUrl = cardCanonicalUrl({
    canonicalPath: payload.path,
    cardId: payload.cardId,
    origin: SITE,
    game: payload.game,
  });
  const canonical = escapeHtml(canonicalUrl);
  const url = canonical;
  const path = escapeHtml(payload.path || '/marketplace');
  const h1 = escapeHtml(payload.name || payload.title);
  const cardLabel = payload.game ? `${tcgBrandName(payload.game)} card` : 'Pokemon card';
  const imageCaption = [payload.name, payload.setName, payload.number, cardLabel].filter(Boolean).join(' ') || payload.title;
  const imageAlt = escapeHtml(imageCaption);
  const hrefFor = (path) => escapeHtml(publicGamePath(path, payload.game) || path || '');
  const imageType = /\.webp(?:$|\?)/i.test(payload.image || '')
    ? 'image/webp'
    : /\.png(?:$|\?)/i.test(payload.image || '')
      ? 'image/png'
      : 'image/jpeg';
  const descriptionMeta = description
    ? `\n  <meta name="description" content="${description}" />\n  <meta property="og:description" content="${description}" />\n  <meta name="twitter:description" content="${description}" />`
    : '';
  const imageMeta = image
    ? `\n  <meta property="og:image" content="${image}" />\n  <meta property="og:image:secure_url" content="${image}" />\n  <meta property="og:image:type" content="${imageType}" />\n  <meta property="og:image:alt" content="${imageAlt}" />\n  <meta name="twitter:image" content="${image}" />`
    : '';
  const figure = image
    ? `\n  <img src="${image}" alt="${imageAlt}" />`
    : '';
  const crumbs = [
    `<a href="${hrefFor('/marketplace')}">Marketplace</a>`,
    payload.setHref ? `<a href="${hrefFor(payload.setHref)}">${escapeHtml(payload.setName)}</a>` : '',
    payload.artistHref ? `<a href="${hrefFor(payload.artistHref)}">${escapeHtml(payload.artist)}</a>` : '',
  ].filter(Boolean).join(' / ');
  const neighborLinks = (payload.neighbors || []).slice(0, 8).map((row) => {
    const id = String(row.id || row.card_id || '');
    const name = escapeHtml(row.name || id);
    const href = hrefFor(row.canonicalPath || row.canonical_path || `/marketplace/${payload.language || 'en'}/cards/${id}`);
    return `<li><a href="${href}">${name}</a></li>`;
  }).join('');
  const jsonLd = payload.name && !String(payload.robots || '').startsWith('noindex')
    ? `\n  <script type="application/ld+json">${JSON.stringify(cardPageJsonLd(payload, { url: canonicalUrl, caption: imageCaption })).replace(/</g, '\\u003c')}</script>`
    : '';
  const descriptionBody = description ? `\n  <p>${description}</p>` : '';
  const offerLabel = aggregateLabel(
    { name: payload.name },
    payload.offers,
    payload.currency,
  );
  const marketMoney = payload.referencePkn
    ? moneyFromPkn(payload.referencePkn, payload.currency || 'EUR')
    : null;
  const snapshotLine = offerLabel
    ? `\n  <p>In stock · ${escapeHtml(offerLabel)} · price snapshot ${escapeHtml(payload.snapshotDate)} · live prices on <a href="${SITE}">Pokoin</a></p>`
    : marketMoney && marketMoney.currency !== 'PKN' && payload.currency
      ? `\n  <p>Out of stock · minimum ${escapeHtml(marketMoney.amount)} ${escapeHtml(marketMoney.currency)} · price snapshot ${escapeHtml(payload.snapshotDate)}</p>`
      : payload.referencePkn
        ? `\n  <p>Market reference ${payload.referencePkn} PKN · price snapshot ${escapeHtml(payload.snapshotDate)} · not a Pokoin offer</p>`
        : `\n  <p>No Pokoin listing is currently for sale. Catalog prices stay on <a href="${SITE}">Pokoin</a>.</p>`;
  const robotsMeta = payload.robots
    ? `\n  <meta name="robots" content="${escapeHtml(payload.robots)}" />`
    : payload.indexable
      ? '\n  <meta name="robots" content="index, follow, max-image-preview:large" />'
      : '';
  const extra = payload.name
    ? `\n  <h1>${h1}</h1>${figure}\n  <nav>${crumbs}</nav>${descriptionBody}${snapshotLine}${neighborLinks ? `\n  <ul>${neighborLinks}</ul>` : ''}`
    : `\n  <p><a href="${path}">${title}</a></p>${figure}${descriptionBody}${snapshotLine}`;
  // The block belongs to a card: a body without the card's own name is not one.
  const block = payload.name
    ? `\n${footerBlockHtml({
      lang: payload.language,
      game: payload.game,
      latestSets: payload.latestSets,
    })}`
    : '';
  return `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>${title}</title>${descriptionMeta}
  <link rel="canonical" href="${canonical}" />
  <link rel="icon" type="image/png" sizes="48x48" href="https://pokoin.com/favicon-48x48.png" />${robotsMeta}
  <meta property="og:type" content="website" />
  <meta property="og:site_name" content="Pokoin" />
  <meta property="og:locale" content="en_US" />
  <meta property="og:title" content="${title}" />
  <meta property="og:url" content="${url}" />${imageMeta}
  <meta name="twitter:card" content="${image ? 'summary_large_image' : 'summary'}" />
  <meta name="twitter:title" content="${title}" />${jsonLd}
</head>
<body>${extra}${block}
</body>
</html>`;
}

/** Temporary API failure for a search bot: retry later, keep the indexed copy. */
export function crawlerUnavailable() {
  return new Response('Card temporarily unavailable', {
    status: 503,
    headers: {
      'content-type': 'text/plain; charset=utf-8',
      'cache-control': 'no-store',
      'retry-after': '300',
      'x-robots-tag': 'noindex',
    },
  });
}

/** Unknown card id for a search bot: a real 404, not a soft-404 SPA shell. */
export function crawlerNotFound() {
  return new Response('Card not found', {
    status: 404,
    headers: {
      'content-type': 'text/plain; charset=utf-8',
      'cache-control': 'public, max-age=300',
      'x-robots-tag': 'noindex',
    },
  });
}

function redirectToCanonical(location, canonicalPath = '') {
  return new Response(null, {
    status: 301,
    headers: {
      location,
      'cache-control': 'public, max-age=3600',
      'x-pokoin-canonical': canonicalPath || '',
    },
  });
}

/**
 * Pokemon lookup first. A 404 probes other games in parallel so an unprefixed
 * One Piece URL can 301 to /one-piece/marketplace/…. A 5xx does not probe.
 */
export async function fetchCardPageForOg(cardId, language, game = '', {
  includeOffers = false,
  fetchImpl = globalThis.fetch,
  probe = true,
} = {}) {
  async function once(gameId, signal) {
    const params = new URLSearchParams({
      cardId: String(cardId),
      language: String(language || 'en'),
      includeOffers: includeOffers ? '1' : '0',
    });
    if (gameId) params.set('game', gameId);
    let response;
    try {
      response = await fetchImpl(`${API_ORIGIN}/api/marketplace-card-page?${params}`, {
        headers: { Accept: 'application/json', 'User-Agent': 'pokoin-origin-og/1' },
        signal,
      });
    } catch (error) {
      if (error?.name === 'AbortError') return null;
      throw error;
    }
    if (response.status === 404) return null;
    if (!response.ok) {
      const error = new Error(`card-page ${response.status}`);
      error.status = response.status;
      throw error;
    }
    const page = await response.json();
    const actual = String(page?.card?.id || page?.card?.card_id || '');
    const expectedGame = gameId || 'pokemon';
    const resolvedGame = String(page?.game || expectedGame);
    const canonical = page?.seo?.canonicalPath || page?.canonicalPath || page?.card?.canonicalPath;
    const target = canonical ? parseCardRequest(canonical) : null;
    // Satellite cards carry a game-less canonical (the API's normal shape);
    // such a canonical belongs to the game the API resolved. A canonical that
    // names a different game prefix still mismatches.
    if (actual !== String(cardId) || resolvedGame !== expectedGame
        || (canonical && (!target || target.cardId !== String(cardId)
          || (target.game || resolvedGame) !== expectedGame))) {
      const error = new Error('card-page identity mismatch');
      error.status = 502;
      throw error;
    }
    return { page, game: String(page.game || gameId || 'pokemon') || 'pokemon' };
  }

  if (game) return once(game);
  const pokemon = await once('');
  if (pokemon) return pokemon;
  if (!probe) return null;

  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 4000);
  try {
    return await Promise.any(SATELLITE_GAME_IDS.map(async (id) => {
      const hit = await once(id, controller.signal);
      if (!hit) throw new Error('miss');
      return hit;
    }));
  } catch (_) {
    return null;
  } finally {
    clearTimeout(timer);
    controller.abort();
  }
}

/**
 * The newest sets of one game, from the API. The same route the app's set column
 * reads, the same origin and headers as every other call here, and no answer but a
 * list ever comes back: a failure, a timeout or a body without `expansions` is an
 * empty answer, which prints the block without set rows instead of costing the page.
 */
async function askFooterLatestSets(id, fetchImpl) {
  const params = new URLSearchParams({ hero: '1', limit: String(LATEST_SET_LIMIT) });
  if (id !== 'pokemon') params.set('game', id);
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), FOOTER_SETS_TIMEOUT_MS);
  try {
    const response = await fetchImpl(`${API_ORIGIN}/api/marketplace-expansion-page?${params}`, {
      headers: { Accept: 'application/json', 'User-Agent': 'pokoin-origin-og/1' },
      signal: controller.signal,
    });
    if (!response?.ok) return [];
    const data = await response.json();
    return Array.isArray(data?.expansions) ? data.expansions : [];
  } catch (_) {
    return [];
  } finally {
    clearTimeout(timer);
  }
}

/**
 * Thousands of card pages are rendered every minute and they all want the same
 * six rows, so a read answers for `FOOTER_SETS_TTL_MS` out of this isolate's
 * memory instead of the API. Only a list with a row in it is kept: a failure, a
 * timeout, a body without a list and an empty list all leave the next render to
 * ask again, and a newer answer replaces an older one.
 *
 * Kept rows are plain data, so a page may read what another page brought. A read
 * on its way is not shared: in this runtime a request that waits on a fetch
 * started by another request can be cancelled with it and never get its answer,
 * so every page that finds nothing to hand over asks on its own.
 */
const footerSetsHeld = new Map();

/** Forget the kept set rows of every game. */
export function clearFooterLatestSets() {
  footerSetsHeld.clear();
}

/**
 * The newest sets of one game, kept in memory between pages. `now` is the clock the
 * age of a kept answer is measured against; a caller that never injects one gets
 * the wall clock, which is what the pages want.
 */
export async function fetchFooterLatestSets(game = '', {
  fetchImpl = globalThis.fetch,
  now = Date.now,
} = {}) {
  const id = knownGameId(game) || 'pokemon';
  const held = footerSetsHeld.get(id);
  if (held && now() - held.readAt < FOOTER_SETS_TTL_MS) return held.rows;
  const rows = await askFooterLatestSets(id, fetchImpl);
  if (rows.length) footerSetsHeld.set(id, { rows, readAt: now() });
  return rows;
}

function payloadFor(page, parsed, game, site, { includeDescription, currency, listingId, robots, indexable }) {
  const payload = buildCardOgPayload(page, {
    language: parsed.language,
    cardId: parsed.cardId,
    includeDescription,
    game,
  });
  payload.currency = currency;
  payload.listingId = listingId;
  payload.indexable = indexable;
  payload.robots = robots || '';
  payload.image = cardOgImageUrl(
    page?.seo?.imageUrl || page?.card?.heroImageUrl || page?.card?.imageUrl || '',
    parsed.cardId,
    site,
  );
  return payload;
}

export async function handleMarketplaceCardOgRequest(request, env, ctx) {
  try {
    return await handleCardOg(request, env, ctx);
  } catch (_) {
    return null;
  }
}

async function handleCardOg(request, env, ctx) {
  const url = new URL(request.url);
  if (request.method !== 'GET' && request.method !== 'HEAD') return null;
  // Language-less printing URLs 301 for every client. Workers Static Assets
  // served the SPA shell here, so the `_redirects` rule never ran.
  const bareCard = languageLessCardRedirectPath(url.pathname);
  if (bareCard) return redirectToCanonical(redirectLocation(url, bareCard), bareCard);
  if (languageLessCardsTree(url.pathname)) return null;

  const force = url.searchParams.get('og') === '1' || url.searchParams.get('bot') === '1';
  const userAgent = request.headers.get('user-agent');
  const parsed = parseCardRequest(url.pathname);
  if (!parsed) return null;

  const bot = isLinkPreviewBot(userAgent, force);
  const search = isSearchEngineBot(userAgent) && !force;
  // Browsers resolve identity through the shared API. YandexBot is a search
  // crawler but not in the link-preview list, so the search flag must admit
  // it. Preview bots stay on the social path and never take 503/404.
  if (!bot && !search) return null;
  const site = siteOriginFromHost(url.hostname);
  const hintedGame = parsed.game || apiGameFromHost(url.hostname);
  const cache = globalThis.caches?.default;
  const currency = currencyFromSearch(url.search) || (search ? 'EUR' : '');
  const listingId = String(url.searchParams.get('listing') || '').replace(/[^\w-]/g, '').slice(0, 80);

  const cacheKey = new Request(
    `${site}/__og/${OG_CACHE_VERSION}/card/${hintedGame || 'lookup'}/${parsed.language}/${parsed.cardId}/${parsed.versions ? 'versions' : 'card'}/${search ? 'search' : 'social'}/${currency || 'none'}/${listingId || 'card'}${normalizeSitePath(url.pathname)}`,
    { method: 'GET' },
  );
  if (cache && !force) {
    try {
      const hit = await cache.match(cacheKey);
      if (hit) {
        const headers = new Headers(hit.headers);
        headers.set('x-pokoin-og-cache', 'hit');
        const canon = headers.get('x-pokoin-canonical') || '';
        const decision = cardCrawlDecision({
          requestPath: url.pathname,
          canonicalPath: canon,
          versions: parsed.versions,
          origin: SITE,
        });
        if (decision.action === 'redirect') return redirectToCanonical(decision.location, decision.canonicalPath);
        return new Response(hit.body, { status: hit.status, headers });
      }
    } catch (_) {
      /* miss */
    }
  }

  let resolved;
  try {
    resolved = await fetchCardPageForOg(parsed.cardId, parsed.language, hintedGame, { includeOffers: search });
  } catch (_) {
    // A search bot must never get the generic SPA shell (200, no canonical, no
    // image) for a card URL: Google clusters those identical shells as
    // duplicates and loses the card image. 503 makes it retry later.
    return search ? crawlerUnavailable() : null;
  }
  if (!resolved?.page) return search ? crawlerNotFound() : null;

  const decisionSeed = payloadFor(resolved.page, parsed, resolved.game, site, {
    includeDescription: search,
    currency,
    listingId,
  });
  const decision = cardCrawlDecision({
    requestPath: url.pathname,
    canonicalPath: decisionSeed.path,
    versions: parsed.versions,
    origin: SITE,
  });
  if (decision.action === 'redirect') {
    const response = redirectToCanonical(decision.location, decision.canonicalPath);
    if (cache?.put && ctx?.waitUntil) ctx.waitUntil(cache.put(cacheKey, response.clone()).catch(() => {}));
    return response;
  }

  const payload = decisionSeed;
  if (parsed.versions) {
    payload.robots = 'noindex, follow';
    payload.indexable = false;
  } else {
    payload.indexable = search;
  }
  payload.latestSets = await fetchFooterLatestSets(resolved.game);
  const html = renderCardOgHtml(payload);
  const robotsHeader = payload.robots
    || (search ? 'index, follow, max-image-preview:large' : 'noindex');
  const response = new Response(html, {
    status: 200,
    headers: {
      'content-type': 'text/html; charset=utf-8',
      'cache-control': `public, max-age=60, s-maxage=${search ? OG_SEARCH_CACHE_TTL_SEC : OG_CACHE_TTL_SEC}`,
      'x-pokoin-og-cache': 'miss',
      'x-pokoin-canonical': payload.path || '',
      'x-robots-tag': robotsHeader,
    },
  });
  if (cache?.put && ctx?.waitUntil) ctx.waitUntil(cache.put(cacheKey, response.clone()).catch(() => {}));
  return response;
}
