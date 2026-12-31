import { FLAG, FORMAT, SET_ICON, SPRITE, scanUrl } from './competitive-assets.js';
import { gameBasename, isPokemonGame, withGameQuery } from './game.js';

export { FLAG, FORMAT, SET_ICON, SPRITE, scanUrl };

export const COMPETITIVE_GAMES = [
  { id: 'pokemon', slug: '', name: 'Pokémon', href: '/marketplace/competitive' },
  { id: 'one_piece', slug: 'one-piece', name: 'One Piece', href: '/one-piece/marketplace/competitive' },
  { id: 'digimon', slug: 'digimon', name: 'Digimon', href: '/digimon/marketplace/competitive' },
  { id: 'gundam', slug: 'gundam', name: 'Gundam', href: '/gundam/marketplace/competitive' },
  { id: 'dragon_ball_super', slug: 'dragon-ball-super', name: 'Dragon Ball Super', href: '/dragon-ball-super/marketplace/competitive' },
  { id: 'lorcana', slug: 'lorcana', name: 'Lorcana', href: '/lorcana/marketplace/competitive' },
  { id: 'star_wars', slug: 'star-wars', name: 'Star Wars', href: '/star-wars/marketplace/competitive' },
  { id: 'battle_spirits_saga', slug: 'battle-spirits-saga', name: 'Battle Spirits Saga', href: '/battle-spirits-saga/marketplace/competitive' },
  { id: 'riftbound', slug: 'riftbound', name: 'Riftbound', href: '/riftbound/marketplace/competitive' },
];

/** Per-game Limitless home used when a deck or event has no valid source URL. */
export const LIMITLESS_GAME_URLS = {
  pokemon: 'https://limitlesstcg.com',
  one_piece: 'https://onepiece.limitlesstcg.com',
};
export const LIMITLESS_DEFAULT_URL = 'https://play.limitlesstcg.com';

export function limitlessGameUrl(gameId) {
  const id = String(gameId || '').toLowerCase();
  return LIMITLESS_GAME_URLS[id] || LIMITLESS_DEFAULT_URL;
}

/** True only for https URLs on limitlesstcg.com or one of its subdomains. */
export function isLimitlessSourceUrl(value) {
  const raw = String(value || '').trim();
  if (!raw) return false;
  try {
    const url = new URL(raw);
    if (url.protocol !== 'https:') return false;
    const host = url.hostname.toLowerCase();
    return host === 'limitlesstcg.com' || host.endsWith('.limitlesstcg.com');
  } catch (_) {
    return false;
  }
}

/** Valid Limitless source URL when given, otherwise the game's Limitless home. */
export function limitlessUrl(sourceUrl, gameId) {
  return isLimitlessSourceUrl(sourceUrl) ? String(sourceUrl).trim() : limitlessGameUrl(gameId);
}

export const TYPE_LABEL = {
  worlds: 'Worlds',
  international: 'International',
  regional: 'Regional',
  special: 'Special',
  national: 'National',
  cl: 'Champions League',
  online: 'Online',
};

export const FORMAT_LABEL = {
  standard: 'Standard',
  'standard-jp': 'Standard (JP)',
  expanded: 'Expanded',
  'expanded-jp': 'Expanded (JP)',
};

export const REGION_LABEL = {
  EU: 'Europe',
  NA: 'North America',
  LA: 'Latin America',
  OC: 'Oceania',
  AS: 'Asia',
  OT: 'Other',
};

export const ALL_TYPES = Object.keys(TYPE_LABEL);
export const ALL_FORMATS = Object.keys(FORMAT_LABEL);
export const ALL_REGIONS = Object.keys(REGION_LABEL);

function stripGameBase(path) {
  const raw = String(path || '');
  const base = gameBasename(raw);
  return base ? (raw.slice(base.length) || '/') : raw;
}

export const COMP_NAV = [
  { to: '/marketplace/competitive', label: 'Overview', match: (path) => { const p = stripGameBase(path); return p === '/marketplace/competitive' || p === '/marketplace/competitive/'; } },
  { to: '/marketplace/competitive/tournaments', label: 'Tournaments', match: (path) => stripGameBase(path).includes('/tournaments') },
  { to: '/marketplace/competitive/decks', label: 'Decks', match: (path) => { const p = stripGameBase(path); return p.includes('/decks') || p.includes('/decklists'); } },
  { to: '/marketplace/competitive/cards', label: 'Cards', match: (path) => stripGameBase(path).includes('/cards') },
  { to: '/marketplace/competitive/players', label: 'Rankings', match: (path) => stripGameBase(path).includes('/players') },
];

const API_BASE = '/api/marketplace-competitive';
const CACHE_TTL_MS = 60_000;
const responseCache = new Map();

export function buildCompetitiveUrl(params = {}) {
  const qs = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) {
    if (value === undefined || value === null || value === '') continue;
    if (Array.isArray(value)) {
      if (value.length) qs.set(key, value.join(','));
    } else {
      qs.set(key, String(value));
    }
  }
  const query = qs.toString();
  const baseUrl = query ? `${API_BASE}?${query}` : API_BASE;
  return withGameQuery(baseUrl);
}

async function fetchJson(params, { ttlMs = CACHE_TTL_MS } = {}) {
  const url = buildCompetitiveUrl(params);
  const now = Date.now();
  const cached = responseCache.get(url);
  if (cached && cached.expiresAt > now) {
    return cached.promise;
  }
  const promise = fetch(url, { headers: { accept: 'application/json' } }).then(async (res) => {
    if (res.status === 404) return null;
    if (!res.ok) {
      throw new Error(`Competitive API error (${res.status})`);
    }
    return res.json();
  }).catch((err) => {
    responseCache.delete(url);
    throw err;
  });
  responseCache.set(url, { expiresAt: now + ttlMs, promise });
  return promise;
}

export function fetchCompetitiveOverview() {
  return fetchJson({ view: 'overview' });
}

export function fetchCompetitiveTournaments({ tab = 'completed', types, formats, regions, q = '', page = 1, limit = 50 } = {}) {
  return fetchJson({
    view: 'tournaments',
    tab,
    types: types && types.length < ALL_TYPES.length ? types : undefined,
    formats: formats && formats.length < ALL_FORMATS.length ? formats : undefined,
    regions: regions && regions.length < ALL_REGIONS.length ? regions : undefined,
    q: q || undefined,
    page,
    limit,
  });
}

export function fetchCompetitiveTournament(id, standingsLimit = 256) {
  return fetchJson({ tournamentId: id, standingsLimit });
}

export function fetchCompetitiveDecks({ format = 'standard', rank = 'points', q = '', page = 1, limit = 100 } = {}) {
  return fetchJson({ view: 'decks', format, rank, q: q || undefined, page, limit });
}

export function fetchCompetitiveDeck(id) {
  return fetchJson({ deckId: id });
}

export function fetchCompetitiveDecklist(id) {
  return fetchJson({ decklistId: id });
}

export function fetchCompetitivePlayers({ rank = 'points', region = '', q = '', page = 1, limit = 50 } = {}) {
  return fetchJson({ view: 'players', rank, region: region || undefined, q: q || undefined, page, limit });
}

export function fetchCompetitivePlayer(id) {
  return fetchJson({ playerId: id });
}

export function fetchCompetitiveSets() {
  return fetchJson({ view: 'sets' }, { ttlMs: 300_000 });
}

export function fetchCompetitiveCards({ set = '', q = '', page = 1, limit = 60 } = {}) {
  return fetchJson({ view: 'cards', set: set || undefined, q: q || undefined, page, limit });
}

export function fetchCompetitiveCard(id) {
  return fetchJson({ cardId: id });
}

export function placeSuffix(n) {
  const value = Number(n) % 100;
  if (value >= 11 && value <= 13) {
    return 'th';
  }
  return ({ 1: 'st', 2: 'nd', 3: 'rd' }[Number(n) % 10] || 'th');
}

export function money(n) {
  return `$${Number(n || 0).toLocaleString('en-US')}`;
}

export function formatUpdatedAt(iso) {
  if (!iso) return 'Updated daily';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return 'Updated daily';
  return `Updated ${d.toLocaleDateString('en-US', { month: 'short', day: 'numeric', year: 'numeric' })}`;
}

/**
 * Format label cleaned for display. Limitless fills its format picker with the
 * placeholder "Select Options" (`One Piece (Select Options)`, or a bare
 * `Select Options`); that is never a real format, so the parenthetical is
 * dropped and a label left with only the placeholder reads as no label.
 */
export function cleanFormatLabel(value) {
  const raw = String(value == null ? '' : value).trim();
  if (!raw) return '';
  const stripped = raw.replace(/\s*\(\s*select\s+options\s*\)\s*$/i, '').trim();
  if (!stripped || /^select\s+options$/i.test(stripped)) return '';
  return stripped;
}

/**
 * A core card that never resolved to a catalog name falls back to its bare
 * code (`EB04-058`). Detect that `SETCODE-NUMBER` shape (or a name that literally
 * equals `${set}-${num}`) so the UI shows the code small instead of as a title.
 * A human name has a space or lacks the hyphen-and-digits tail.
 */
export function isCodeOnlyCardName(name, set, num) {
  const value = String(name || '').trim();
  if (!value || /\s/.test(value)) return false;
  if (/^[A-Z0-9]+-\d+$/i.test(value)) return true;
  if (set && num) {
    const code = `${String(set).trim()}-${String(num).trim()}`;
    if (code !== '-' && value.toLowerCase() === code.toLowerCase()) return true;
  }
  return false;
}

/**
 * A menu link read as a card leaves a word where the number belongs (`OP18` /
 * `THE`). Real numbers have a digit (`058`, `TG05`) or are the one letter of a
 * basic energy (`L`). An absent number keeps the card.
 */
export function isRealCollectorNumber(num) {
  const value = String(num == null ? '' : num).trim();
  if (!value) return true;
  return /\d/.test(value) || value.length < 3; // 058, TG05, L; not THE
}

/** Star Wars leaders and bases are printed lying down; their scans stand upright. */
export function leadersLieDown(gameId) {
  return gameId === 'star_wars';
}

/**
 * The archetype's most recent decklist, for the "Newest list" / "Sell this
 * deck" actions. Picks the newest-dated result that actually has a list, using
 * the ISO date; with no usable dates it keeps the first listed result. Returns
 * null when nothing qualifies.
 */
export function newestDecklist(results) {
  const pool = (Array.isArray(results) ? results : []).filter((r) => r && r.list && r.hasList);
  if (!pool.length) return null;
  const time = (r) => {
    const t = Date.parse(String(r.iso || ''));
    return Number.isFinite(t) ? t : 0;
  };
  let best = pool[0];
  for (const r of pool) if (time(r) > time(best)) best = r;
  return best;
}

export function cardImageSrc(card) {
  if (!card) return '';
  if (card.scanUrl) return card.scanUrl;
  return isPokemonGame() ? scanUrl(card.set, card.num) : '';
}

export function cardDestinationHref(card) {
  if (!card) return '/marketplace/competitive/cards';
  if (card.marketplacePath) return card.marketplacePath;
  if (card.cardId) return `/marketplace/competitive/cards/${card.cardId}`;
  const query = String(card.name || '').replace(/\s+\w{2,4}\s+\d+.*$/, '').trim();
  return `/marketplace/search?q=${encodeURIComponent(query || card.name || '')}`;
}

export function shareTierClass(share) {
  const n = Number(share || 0);
  if (n >= 20) return 'comp-share-t5';
  if (n >= 10) return 'comp-share-t4';
  if (n >= 5) return 'comp-share-t3';
  if (n >= 2) return 'comp-share-t2';
  return 'comp-share-t1';
}

export function placeTierClass(place) {
  const n = parseInt(String(place || ''), 10);
  if (n === 1) return 'comp-place-gold';
  if (n === 2) return 'comp-place-silver';
  if (n === 3) return 'comp-place-bronze';
  return 'comp-place-other';
}

export function parseFeaturedResult(feat) {
  if (!feat) return null;
  let place = feat.place != null && feat.place !== '' ? parseInt(String(feat.place), 10) || null : null;
  let event = String(feat.event || '').trim();
  let player = String(feat.player || '').trim();
  const flag = String(feat.flag || feat.eventCountry || '').trim();
  const list = String(feat.list || '').trim();

  if ((!place || !event || !player) && feat.line) {
    const raw = String(feat.line).replace(/^Featured\s*[·•-]\s*/i, '').trim();
    const pm = raw.match(/^(\d+)(?:st|nd|rd|th)?\s*(?:Place)?\s+(.+)$/i);
    let rest = raw;
    if (pm) {
      if (!place) place = parseInt(pm[1], 10) || null;
      rest = pm[2].trim();
    }
    const dashIdx = rest.lastIndexOf(' - ');
    const emDashIdx = rest.lastIndexOf(' — ');
    const splitAt = Math.max(dashIdx, emDashIdx);
    if (splitAt > 0) {
      if (!event) event = rest.slice(0, splitAt).trim();
      if (!player) player = rest.slice(splitAt + 3).trim();
    } else if (!event) {
      event = rest;
    }
  }

  if (!place && !event && !player) return null;
  const placeLabel = place ? `${place}${placeSuffix(place)}` : '';
  return { place, placeLabel, event, player, flag, list };
}
