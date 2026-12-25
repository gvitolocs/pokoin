import { cardReference, chatQty } from './chat-listing.js';
import { rewriteCanonicalCardPath } from './card-stub.js';
import { game, knownGameId, publicGamePath } from './game.js';
import { formatPkn, moneyFromPkn } from './pkn.js';
import { formatLocal } from './pricer.js';
import { isScanDeskPath, peekScanPokoContext } from './scan-poko-context.js';

const CART_KEY = 'pokoin.cartItems';
const WATCH_KEY = 'pokoin.watchlistIds';

function peekBrowserCart(limit = 24) {
  if (typeof localStorage === 'undefined') return [];
  try {
    const parsed = JSON.parse(localStorage.getItem(CART_KEY) || '[]');
    if (!Array.isArray(parsed)) return [];
    return parsed.slice(0, limit).map((row) => ({
      cardId: String(row?.cardId || row?.card?.id || ''),
      name: String(row?.name || row?.card?.name || ''),
      qty: Number(row?.qty) || 0,
      pricePkn: Number(row?.pricePkn) || 0,
      sellerName: String(row?.sellerName || ''),
      condition: String(row?.condition || ''),
      language: String(row?.language || ''),
    })).filter((row) => row.cardId && row.qty > 0);
  } catch (_) {
    return [];
  }
}

function peekBrowserWatchlist(limit = 24) {
  if (typeof localStorage === 'undefined') return [];
  try {
    const parsed = JSON.parse(localStorage.getItem(WATCH_KEY) || '[]');
    if (!Array.isArray(parsed)) return [];
    return parsed.map((id) => String(id)).filter((id) => /^\d+$/.test(id)).slice(0, limit);
  } catch (_) {
    return [];
  }
}

/** Reserved peer for the Poko assistant in Messages / chat dock. */
export const POKO_PEER = 'poko';
/** The name shown beside the `AI` pill, so a row reads "Poko Pro" + "AI". */
export const POKO_DISPLAY = 'Poko Pro';
/** The name on its own, where no pill follows it. */
export const POKO_FULL_NAME = 'Poko Pro AI';
/** The one sentence that says who may ask: the lock's line and a refusal share it. */
export const POKO_SILVER_NOTE = `${POKO_FULL_NAME} is part of Pokoin Silver.`;
export const POKO_LEDE = 'Pokoin market assistant';

/** The code the server answers an ask with when the member has no Silver. */
export const POKO_SILVER_REQUIRED_CODE = 'silver_required';

/**
 * Whether an answer to an ask was the assistant refusing it for want of Silver,
 * rather than any other failure. `getJson` errors carry `status` and the decoded `body`.
 */
export function isSilverRefusal(err) {
  return err?.status === 403 && err?.body?.code === POKO_SILVER_REQUIRED_CODE;
}

/**
 * Who may ask the assistant: 'signed-out' before any session, 'unknown' while
 * the profile is still loading (the composer paints as usual and the server is
 * the gate), 'locked' for a member without Silver, 'open' for one with it.
 * `silver` comes from the account store, never recomputed here.
 */
export function pokoAccess({ signedIn = false, profileKnown = false, silver = false } = {}) {
  if (!signedIn) return 'signed-out';
  if (!profileKnown) return 'unknown';
  return silver ? 'open' : 'locked';
}

/**
 * Whether the assistant may be asked, once the 403 it answered is taken in. The
 * refusal covers what the account cannot answer yet — no Silver verdict read in this
 * page view — and retires the moment the account answers: Silver, another member
 * signed in, or signed out. `refusedUid` is the uid the refusal was heard for, so it
 * cannot outlive that member.
 */
export function pokoAsk({
  signedIn = false,
  profileKnown = false,
  silver = false,
  refusedUid = '',
  uid = '',
} = {}) {
  const access = pokoAccess({ signedIn, profileKnown, silver });
  if (access === 'open' || access === 'signed-out') return access;
  if (refusedUid && refusedUid === uid) return 'locked';
  return access;
}

export function isPokoPeer(value) {
  return String(value || '').trim().toLowerCase() === POKO_PEER;
}

const HISTORY_PREFIX = 'pokoin.pokoChat.';

/**
 * The card desk the user is viewing, as a chat card reference. Card.jsx
 * publishes it so the Poko composer can offer it as a chip; it never reaches
 * Poko on its own.
 */
let activeDeskCard = null;
const deskListeners = new Set();

function publishDesk(next) {
  const same = (next?.cardId || '') === (activeDeskCard?.cardId || '')
    && (next?.cardName || '') === (activeDeskCard?.cardName || '')
    && (next?.imageUrl || '') === (activeDeskCard?.imageUrl || '');
  activeDeskCard = next;
  if (!same) for (const listener of deskListeners) listener(next);
  return next;
}

export function setActiveDeskCard(card) {
  const row = card ? cardReference(card) : null;
  return publishDesk(row?.cardId ? row : null);
}

export function getActiveDeskCard() {
  return activeDeskCard;
}

export function clearActiveDeskCard() {
  publishDesk(null);
}

export function subscribeActiveDeskCard(listener) {
  deskListeners.add(listener);
  return () => deskListeners.delete(listener);
}

function sameTags(a, b) {
  return a.length === b.length && a.every((row, index) => JSON.stringify(row) === JSON.stringify(b[index]));
}

/**
 * The page-card chip in the Poko composer: on a card desk, Poko offers that
 * card as an ordinary removable card tag (flagged `pageCard`). Only tags in
 * the composer reach Poko; there is no implicit "card being viewed".
 * - Seller chats never get one (`poko` false strips it).
 * - × turns page chips off for the rest of this Poko conversation (`off`).
 * - A sent chip is not offered again in this conversation (`used`), but a
 *   different card is: navigating swaps an unsent chip for the new card.
 * - Leaving card desks drops an unsent chip.
 * Returns `tags` itself when nothing changes.
 */
export function reconcilePokoPageChip(tags = [], { pageCard = null, poko = false, off = false, used = [] } = {}) {
  const list = Array.isArray(tags) ? tags : [];
  const id = String(pageCard?.cardId || '');
  const rest = list.filter((row) => !row?.pageCard);
  const wanted = poko && !off && id && !used.includes(id)
    && !rest.some((row) => String(row?.cardId || '') === id)
    && rest.length < 4;
  let next = rest;
  if (wanted) {
    const prior = list.find((row) => row?.pageCard && String(row.cardId || '') === id);
    next = [{ ...pageCard, qty: chatQty(prior?.qty ?? 1), pageCard: true }, ...rest];
  }
  return sameTags(list, next) ? list : next;
}

export function normalizePokoEvent(row = {}) {
  const role = row.role === 'assistant' || row.mine === false ? 'assistant' : 'user';
  const cards = Array.isArray(row.cards)
    ? row.cards
    : (Array.isArray(row.listings) ? row.listings : []);
  return {
    id: String(row.id || ''),
    role,
    mine: role === 'user',
    text: String(row.text || ''),
    cards,
    listings: cards,
    images: Array.isArray(row.images) ? row.images : [],
    source: String(row.source || ''),
    metadata: row?.metadata && typeof row.metadata === 'object' ? row.metadata : null,
    turnId: String(row.turnId || ''),
    clientTurnId: String(row.clientTurnId || ''),
    createdAt: row.createdAt || null,
  };
}

export const POKO_CHAT_PAGE = 20;
/** Soft cap for an open thread after scroll-up loads (not the initial page). */
const POKO_CHAT_MEMORY = 200;

const ROLE_ORDER = { user: 0, assistant: 1 };

/**
 * Chat order: time, then a question always before its answer. Old turns were
 * stored with one shared timestamp, so a tie must never fall to the random id.
 */
export function comparePokoEvents(a, b) {
  const at = Date.parse(a.createdAt) || 0;
  const bt = Date.parse(b.createdAt) || 0;
  if (a.turnId && a.turnId === b.turnId && a.role !== b.role) {
    return ROLE_ORDER[a.role] - ROLE_ORDER[b.role];
  }
  if (at !== bt) return at - bt;
  if (a.role !== b.role) return ROLE_ORDER[a.role] - ROLE_ORDER[b.role];
  return String(a.id).localeCompare(String(b.id));
}

export function mergePokoEvents(...pages) {
  const byId = new Map();
  for (const page of pages) {
    for (const raw of page || []) {
      const event = normalizePokoEvent(raw);
      if (!event.id) continue;
      byId.set(event.id, event);
    }
  }
  return [...byId.values()].sort(comparePokoEvents).slice(-POKO_CHAT_MEMORY);
}

/** Fingerprint a user turn so optimistic local-* rows survive until the server twin arrives. */
export function pokoUserTurnKey(row = {}) {
  const text = String(row?.text || '');
  const images = Array.isArray(row?.images) ? row.images.length : 0;
  const cards = (Array.isArray(row?.cards) ? row.cards : (Array.isArray(row?.listings) ? row.listings : []))
    .map((card) => String(card?.cardId || card?.id || card?.card_id || card?.name || card?.cardName || ''))
    .filter(Boolean)
    .join(',');
  return `${text}\0${images}\0${cards}`;
}

/** Stable fingerprint so idle history polls can skip setState. */
export function pokoEventsSignature(events = []) {
  return (Array.isArray(events) ? events : []).map((row) => {
    const cards = (Array.isArray(row?.cards) ? row.cards : (Array.isArray(row?.listings) ? row.listings : []))
      .map((card) => String(card?.cardId || card?.id || card?.name || ''))
      .join(',');
    const images = Array.isArray(row?.images) ? row.images.length : 0;
    return [
      String(row?.id || ''),
      String(row?.role || ''),
      String(row?.text || ''),
      String(row?.source || ''),
      String(row?.metadata?.kind || ''),
      String(row?.metadata?.batchId || ''),
      images,
      cards,
      pokoListFingerprint(row),
    ].join('\0');
  }).join('|');
}

/**
 * A Poko turn that asks the seller to decide what happens to CardTrader
 * listings not actively listed on Pokoin. The renderer swaps its plain bubble
 * for the interactive sync card on these.
 */
export function isCardTraderSyncPrompt(event) {
  return event?.source === 'cardtrader_sync_prompt' || event?.metadata?.kind === 'cardtrader_sync_prompt';
}

/**
 * A Poko turn alerting the seller that daily repricing dropped one or more
 * listings by at least 10% in a single day, with 1-click Keep / Restore actions.
 */
export function isPriceDropAlertPrompt(event) {
  return event?.source === 'price_drop_alert' || event?.metadata?.kind === 'price_drop_alert';
}

/** The one block version the web draws. */
const POKO_LIST_V = 1;
/** The row shapes the ranked-list renderer knows. */
const POKO_LIST_VARIANTS = ['price-gain', 'spread'];
/** A market's own short name, printed before the price that market states. */
const POKO_LIST_MARKETS = { cardtrader: 'CT', cardmarket: 'CM', pokoin: 'PK', tcgplayer: 'TCG' };
/** The periods the web can reload and label, in the order it offers them. */
const POKO_LIST_PERIODS = [[1, '1D'], [7, '7D'], [30, '1M']];
/** The fields a period reload sends back, exactly as the server names them. */
const POKO_LIST_QUERY_TEXT = ['tool', 'direction', 'subject'];
/** The longest subject worth putting in a query string. */
const POKO_LIST_SUBJECT_MAX = 200;
/** A reload never asks for more rows than the biggest list the block can carry. */
const POKO_LIST_LIMIT_MAX = 100;
/** The rows one card draws, however many the block carries: a longer list is already
 *  taller than the thread it sits in. */
const POKO_LIST_ROWS_MAX = 20;
/** The longest each text field of a block may be. The block is text from a server, and
 *  a card name of five kilobytes is not a card name. The header's window line shares the
 *  title's room because the longest thing a block puts there is the pair of markets a
 *  spread was measured between. */
const POKO_LIST_CUTS = { name: 120, set: 120, number: 24, title: 80, window: 80, note: 200 };
/** The longest path worth following from a block. */
const POKO_LIST_PATH_MAX = 240;
/** The stores a price link may point at: this list is the whole trust boundary. */
const POKO_LIST_STORE_HOSTS = new Set([
  'www.cardmarket.com',
  'cardmarket.com',
  'www.tcgplayer.com',
  'tcgplayer.com',
  'www.cardtrader.com',
  'cardtrader.com',
]);
/** The one section of this site a row's own path may name: the card desks live under it.
 *  Anywhere else the path is dropped and the desk is built from the row's `cardId`. */
const POKO_LIST_SITE_SEGMENTS = new Set(['marketplace']);

/**
 * One field of the block as text: a string or a number, trimmed, and nothing at all for
 * anything else. An object never reaches the page as `[object Object]`.
 */
function cleanText(value) {
  if (typeof value === 'number') return Number.isFinite(value) ? String(value) : '';
  if (typeof value !== 'string') return '';
  return value.trim();
}

function cleanCut(value, max) {
  return cleanText(value).slice(0, max);
}

/** The first of the block's own fields that says anything. */
function cleanChoice(values, max) {
  for (const value of values) {
    const text = cleanCut(value, max);
    if (text) return text;
  }
  return '';
}

/** `cardmarket`, `cardmarket_lowest_offer` and `Cardmarket` all read `CM`. A market the
 *  list does not know gives the side no name: printing `Lowess` is not information. */
function pokoListMarket(market) {
  const key = cleanText(market).toLowerCase().replace(/[^a-z]/g, '');
  for (const [name, tag] of Object.entries(POKO_LIST_MARKETS)) {
    if (key.startsWith(name)) return { key: name, tag };
  }
  return { key: '', tag: '' };
}

/** A currency code the list will put a mark on: three capital letters, or nothing. */
function pokoListCurrency(value) {
  const code = cleanText(value).toUpperCase();
  return /^[A-Z]{3}$/.test(code) ? code : '';
}

/** The catalog id of a row, digits only. It is the one thing a card page is built from. */
function pokoListCardId(value) {
  const raw = cleanText(value);
  return /^\d{1,12}$/.test(raw) ? raw : '';
}

/** An amount in the currency that states it, two decimals, the site's own formatter. */
function pokoListMoney(amount, code) {
  return code ? formatLocal(amount, { code }) : amount.toFixed(2);
}

/**
 * One side of a spread row: the price one market states, in that market's own currency.
 * An amount that is not a positive number is no price, and a row never carries the
 * object the server sent.
 */
function pokoListSide(side) {
  const amount = Number(side?.amount);
  if (!Number.isFinite(amount) || amount <= 0) return null;
  const market = pokoListMarket(side?.market);
  return {
    market: market.key,
    tag: market.tag,
    currency: pokoListCurrency(side?.currency),
    amount,
    url: pokoListStoreUrl(side?.url),
  };
}

function pokoListSideText(side) {
  if (!side) return '';
  const shown = pokoListMoney(side.amount, side.currency);
  return side.tag ? `${side.tag} ${shown}` : shown;
}

/**
 * The two PKN prices of a gain row, and the unit the block measured them in. Any unit
 * other than PKN is a block the money helpers would print wrong, so the selector
 * rejects it rather than relabel it.
 */
function pokoListGain(gain) {
  const from = Number(gain?.from);
  const to = Number(gain?.to);
  if (!Number.isFinite(from) || !Number.isFinite(to) || from <= 0 || to <= 0) return null;
  return { from, to, unit: cleanText(gain?.unit).toUpperCase() || 'PKN' };
}

/**
 * What the chip says and which way it points. The block's own word is the direction:
 * a `down` chip is a fall whatever its number reads as. Without one, the sign of the
 * number decides, and a fall is never drawn as a rise.
 */
export function pokoListChip(chip) {
  const pct = Number(chip?.pct);
  if (!Number.isFinite(pct)) return null;
  const down = cleanText(chip?.direction).toLowerCase() === 'down' || pct < 0;
  return { down, label: `${down ? '-' : pct > 0 ? '+' : ''}${Math.abs(pct).toFixed(1)}%` };
}

/**
 * One row, read out of the block and copied: the rank falls back to the place the row
 * ends up in, a link survives only when this site answers at it, and every field is cut
 * to what the card has room for.
 */
function pokoListRow(row, place, variant) {
  const name = cleanCut(row.name, POKO_LIST_CUTS.name);
  if (!name) return null;
  const rank = Number(row.rank);
  return {
    rank: Number.isInteger(rank) && rank >= 1 && rank <= 999 ? rank : place + 1,
    cardId: pokoListCardId(row.cardId),
    name,
    setName: cleanCut(row.setName, POKO_LIST_CUTS.set),
    cardNumber: cleanCut(row.cardNumber, POKO_LIST_CUTS.number),
    link: pokoListSitePath(row.link) || pokoListSitePath(row.path),
    chip: pokoListChip(row.chip),
    gain: variant === 'price-gain' ? pokoListGain(row.gain) : null,
    buy: pokoListSide(row.buy),
    sell: pokoListSide(row.sell),
  };
}

/** The rows the foot states: the block's own count when it is a whole number that can
 *  cover the rows it carries, and never more than the card can draw. */
function pokoListTotal(value, carried) {
  const total = Number(value);
  if (!Number.isInteger(total) || total < carried) return carried;
  return Math.min(total, POKO_LIST_ROWS_MAX);
}

/**
 * The ranked list an assistant answer carries, or `null`. A block that is not
 * well-formed — another version, a variant the web cannot draw, no row with a
 * name, gain prices in anything but PKN — is no block at all, so the answer falls
 * back to its plain text bubble. `windows` and `query` are what says whether the
 * list may be reloaded: an empty `windows` is a block the web reads once, and draws
 * the static pill for.
 */
export function pokoListBlock(event) {
  const list = event?.metadata?.kind === 'ranked_list' ? event.metadata.list : null;
  if (!list || typeof list !== 'object') return null;
  if (Number(list.v) !== POKO_LIST_V) return null;
  const variant = cleanText(list.variant);
  if (!POKO_LIST_VARIANTS.includes(variant)) return null;
  const header = list.header && typeof list.header === 'object' ? list.header : {};
  const rows = [];
  for (const row of Array.isArray(list.rows) ? list.rows : []) {
    if (rows.length >= POKO_LIST_ROWS_MAX) break;
    if (!row || typeof row !== 'object') continue;
    const clean = pokoListRow(row, rows.length, variant);
    if (clean) rows.push(clean);
  }
  if (!rows.length) return null;
  if (variant === 'price-gain' && rows.some((row) => row.gain && row.gain.unit !== 'PKN')) return null;
  return {
    variant,
    title: cleanCut(header.title, POKO_LIST_CUTS.title),
    // The pill says what the numbers were measured over: the window when the
    // block gives one, else the basis it states.
    window: cleanChoice([header.window, list.window, header.basis, list.basis], POKO_LIST_CUTS.window),
    footnote: cleanText(list.footnote?.text ?? list.footnote).slice(0, POKO_LIST_CUTS.note),
    windows: pokoListWindows(list.windows),
    query: list.query && typeof list.query === 'object' ? { ...list.query } : null,
    total: pokoListTotal(list.total, rows.length),
    rows,
  };
}

/** The periods a block offers that the web can name: 1, 7 and 30 days, in that order. */
export function pokoListWindows(windows) {
  const list = Array.isArray(windows) ? windows : [];
  return POKO_LIST_PERIODS
    .map(([days]) => days)
    .filter((days) => list.some((row) => Number(row) === days));
}

/**
 * The options of the header's period control, one per offered window, with the
 * option the answer itself states marked `selected`. No `windows` in the block is
 * no options: the list is a snapshot and keeps its window pill.
 */
export function pokoListPeriods(block) {
  const offered = pokoListWindows(block?.windows);
  if (!offered.length) return [];
  const days = Number(block?.query?.days);
  return POKO_LIST_PERIODS
    .filter(([value]) => offered.includes(value))
    .map(([value, label]) => ({ days: value, label, selected: value === days }));
}

/** The window nearest what was asked for, so a period outside the offer still loads. */
function pokoListNearest(days, offered) {
  return offered.reduce((best, row) => (Math.abs(row - days) < Math.abs(best - days) ? row : best), offered[0]);
}

/**
 * The query of one period reload, from the block's own `query`: only the fields the
 * server names, only those it gave, and a `days` that is one the block offers.
 */
export function pokoListQueryParams(block, days = 0) {
  const query = block?.query && typeof block.query === 'object' ? block.query : {};
  const params = {};
  for (const field of POKO_LIST_QUERY_TEXT) {
    const value = cleanText(query[field]);
    if (value) params[field] = value.slice(0, field === 'subject' ? POKO_LIST_SUBJECT_MAX : 40);
  }
  const limit = Math.round(Number(query.limit));
  if (Number.isFinite(limit) && limit > 0) {
    params.limit = String(Math.min(limit, POKO_LIST_LIMIT_MAX));
  }
  const offered = pokoListWindows(block?.windows);
  const wanted = Number(days) || Number(query.days);
  if (offered.length && Number.isFinite(wanted) && wanted > 0) {
    params.days = String(offered.includes(wanted) ? wanted : pokoListNearest(wanted, offered));
  }
  return params;
}

/**
 * A store address the list may link to, or `''`. The block's `url` is the server's
 * text, so it has to survive being put in an `href`: `https:` only, a host on the
 * list above, and no port, user or password riding along with it.
 */
export function pokoListStoreUrl(value) {
  const raw = cleanText(value);
  if (!raw) return '';
  let url;
  try {
    url = new URL(raw);
  } catch (_) {
    return '';
  }
  if (url.protocol !== 'https:') return '';
  if (!POKO_LIST_STORE_HOSTS.has(url.hostname.toLowerCase())) return '';
  if (url.port || url.username || url.password) return '';
  return url.toString();
}

/**
 * A path of this site, or `''`. The block's own link is server text, so it is followed
 * only when it is one slash, a section the router answers at, and nothing that could
 * turn the rest of it into another host: no scheme, no second slash, no backslash, no
 * control character.
 */
export function pokoListSitePath(value) {
  const raw = cleanText(value);
  if (!raw.startsWith('/') || raw.startsWith('//')) return '';
  if (raw.length > POKO_LIST_PATH_MAX) return '';
  if (/[\s\u0000-\u001f\u007f\\]/.test(raw)) return '';
  const segment = /^\/([a-z0-9][a-z0-9-]*)/.exec(raw)?.[1] || '';
  return POKO_LIST_SITE_SEGMENTS.has(segment) ? raw : '';
}

/**
 * Where a row's name goes: this site's own desk for the row's `cardId`, in the language
 * the page is read in and under the game it is inside — the same path builder the card
 * tiles use. The path the block carries is kept only when it is ours, and even then only
 * as a hint: the row's id rewrites it, so a link cannot name a card other than the one
 * the row is.
 */
export function pokoListRowTarget(row, { language = 'en', gameId = '' } = {}) {
  const own = pokoListSitePath(row?.link) || pokoListSitePath(row?.path);
  const path = rewriteCanonicalCardPath(own, pokoListCardId(row?.cardId), language);
  if (!path) return '';
  return publicGamePath(path, gameId) || path;
}

/** The block's share of an event fingerprint: every field the card draws, so an answer
 *  that keeps the rows and moves the money is still a new row of the thread. */
function pokoListFingerprint(event) {
  const list = pokoListBlock(event);
  if (!list) return '';
  const rows = list.rows.map((row) => [
    row.rank,
    row.cardId,
    row.name,
    row.cardNumber,
    row.link,
    row.gain ? `${row.gain.from}|${row.gain.to}|${row.gain.unit}` : '',
    row.chip ? row.chip.label : '',
    pokoListSideKey(row.buy),
    pokoListSideKey(row.sell),
  ].join('|')).join(',');
  return [list.variant, list.title, list.window, list.footnote, list.total, rows].join(':');
}

function pokoListSideKey(side) {
  if (!side) return '';
  return [side.market, side.currency, side.amount, side.url].join('~');
}

/**
 * The two prices of a price-gain row. The block stores PKN, so the reader's own
 * display currency and unit decide how they read: PKN digits when they prefer
 * PKN or their currency is not known yet, fiat at two decimals otherwise. An
 * empty string is a side the row does not have.
 */
export function pokoListGainLine(gain, { currency = '', preferPkn = false } = {}) {
  const code = pokoListCurrency(currency);
  const side = (value) => {
    const amount = Number(value);
    if (!Number.isFinite(amount) || amount <= 0) return '';
    if (preferPkn || !code || code === 'PKN') return formatPkn(amount);
    // The peg knows EUR, USD and DKK. A currency it has no rate for reads as no price,
    // rather than as euros with someone else's sign on it.
    const money = moneyFromPkn(amount, code);
    return money ? pokoListMoney(Number(money.amount), money.currency) : '';
  };
  return { from: side(gain?.from), to: side(gain?.to) };
}

/**
 * The two sides of a spread row, each in its own market's currency and never
 * converted. A side the block does not give comes back empty, so the row prints
 * the one price it has.
 */
export function pokoListSpreadLine(buy, sell) {
  return { buy: pokoListSideText(pokoListSide(buy)), sell: pokoListSideText(pokoListSide(sell)) };
}

/**
 * Metadata for the assistant row a send builds from its own answer. A reply that
 * carries the list block must keep it on that row, or the ranked rows would only
 * appear on the next poll. The kind it writes is the kind the card is drawn as, so
 * an answer that already says what it is keeps its own word, and a block the web
 * cannot draw is not called a list.
 */
export function pokoAnswerMetadata(result) {
  const base = result?.metadata && typeof result.metadata === 'object' ? result.metadata : null;
  const list = result?.list && typeof result.list === 'object' ? result.list : base?.list;
  if (!list) return base;
  const known = cleanText(base?.kind);
  const ranked = pokoListBlock({ metadata: { kind: 'ranked_list', list } });
  if (!known && !ranked) return base;
  return { ...(base || {}), kind: known || 'ranked_list', list };
}

/** Keep optimistic local-* rows until a matching server user turn arrives. */
export function reconcilePokoEvents(current, serverEvents) {
  const server = mergePokoEvents(serverEvents);
  const serverUsers = server.filter((row) => row.role === 'user');
  // The server echoes our optimistic id; the text fingerprint is the fallback
  // for turns stored before clientTurnId existed.
  const serverClientIds = new Set(serverUsers.map((row) => row.clientTurnId).filter(Boolean));
  const serverUserKeys = new Set(serverUsers.map((row) => pokoUserTurnKey(row)));
  const pendingLocal = (current || []).filter((row) => {
    const id = String(row?.id || '');
    if (!id.startsWith('local-')) return false;
    return !serverClientIds.has(id) && !serverUserKeys.has(pokoUserTurnKey(row));
  });
  return mergePokoEvents(
    (current || []).filter((row) => !String(row?.id || '').startsWith('local-')),
    server,
    pendingLocal,
  );
}

export function readPokoHistory(uid) {
  if (!uid) return { events: [], hasMore: false };
  try {
    const raw = JSON.parse(localStorage.getItem(`${HISTORY_PREFIX}${uid}`) || 'null');
    if (Array.isArray(raw)) {
      const events = mergePokoEvents(raw).slice(-POKO_CHAT_PAGE);
      return { events, hasMore: raw.length > events.length || events.length >= POKO_CHAT_PAGE };
    }
    if (raw && typeof raw === 'object' && Array.isArray(raw.events)) {
      const events = mergePokoEvents(raw.events).slice(-POKO_CHAT_PAGE);
      const hasMore = typeof raw.hasMore === 'boolean'
        ? raw.hasMore
        : (raw.events.length > events.length || events.length >= POKO_CHAT_PAGE);
      return { events, hasMore };
    }
    return { events: [], hasMore: false };
  } catch (_) {
    return { events: [], hasMore: false };
  }
}

export function writePokoHistory(uid, events, hasMore = false) {
  if (!uid) return;
  try {
    const page = mergePokoEvents(events).slice(-POKO_CHAT_PAGE);
    localStorage.setItem(`${HISTORY_PREFIX}${uid}`, JSON.stringify({
      events: page,
      hasMore: Boolean(hasMore) || (Array.isArray(events) && events.length > page.length),
    }));
  } catch (_) {
    /* private mode */
  }
}

export function pokoHistoryHasMore(result) {
  if (typeof result?.hasMore === 'boolean') return result.hasMore;
  return (result?.events || []).length >= POKO_CHAT_PAGE;
}

export function pokoPreview(events = []) {
  const last = [...events].reverse().find((row) => row?.text || (row?.listings || row?.cards || []).length || (row?.images || []).length);
  if (!last) return 'Ask about cards, prices, and liquidity';
  if (last.text) return last.text;
  if ((last.images || []).length) return 'Photo attached';
  const card = (last.listings || last.cards || [])[0];
  return card?.cardName || card?.name || 'Card attached';
}

function toPokoCard(row = {}) {
  const path = String(row?.canonicalPath || row?.canonical_path || row?.href || row?.path || '');
  return {
    cardId: String(row?.cardId || row?.id || row?.card_id || ''),
    name: String(row?.cardName || row?.name || ''),
    setName: String(row?.setName || row?.set || row?.set_name || ''),
    condition: String(row?.condition || ''),
    language: String(row?.language || ''),
    canonicalPath: path,
    path,
    imageUrl: String(row?.imageUrl || row?.cardImageUrl || row?.heroImageUrl || ''),
    game: knownGameId(row?.game) || game().id,
  };
}

/** Map dock / chat listing tags into the poko-chat BFF card shape. */
export function tagsToPokoCards(tags = []) {
  return (Array.isArray(tags) ? tags : []).slice(0, 8).map(toPokoCard).filter((row) => row.cardId || row.name);
}

/** The desk card fields name the first attached card only — never the page being viewed. */
export function buildPokoPageContext({ pathname = '', cards = [], images = [] } = {}) {
  const desk = cards[0] || null;
  const path = String(pathname || '').slice(0, 300);
  const scan = isScanDeskPath(path) ? peekScanPokoContext() : null;
  return {
    channel: 'website-messages',
    path,
    deskCardId: desk?.cardId || '',
    deskCardName: desk?.name || '',
    deskSetName: desk?.setName || '',
    watchlistIds: peekBrowserWatchlist(24),
    cart: peekBrowserCart(24),
    attachedCards: cards,
    attachedImages: images,
    ...(scan ? { scan } : {}),
  };
}

/** Default ask when the user sends from a desk with no typed message. */
export function defaultPokoDeskPrompt(card) {
  const name = String(card?.name || 'this card').trim();
  const set = String(card?.setName || '').trim();
  const id = String(card?.cardId || '').trim();
  const label = [name, set ? `(${set})` : '', id ? `id=${id}` : ''].filter(Boolean).join(' ');
  return `Quote Pokoin sold median, current asks, and liquidity for ${label}. Lead with site analytics — do not invent a different card.`;
}

export function cleanPokoImages(urls = []) {
  return (Array.isArray(urls) ? urls : [])
    .map((url) => String(url || '').trim())
    .filter((url) => /^https?:\/\//i.test(url))
    .slice(0, 8);
}
