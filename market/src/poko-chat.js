import { cardReference, chatQty } from './chat-listing.js';
import { game, knownGameId } from './game.js';
import { formatPkn, moneyFromPkn } from './pkn.js';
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
/** The stores a price link may point at: this list is the whole trust boundary. */
const POKO_LIST_STORE_HOSTS = new Set([
  'www.cardmarket.com',
  'cardmarket.com',
  'www.tcgplayer.com',
  'tcgplayer.com',
  'www.cardtrader.com',
  'cardtrader.com',
]);

function cleanText(value) {
  return String(value ?? '').trim();
}

/** `cardmarket`, `cardmarket_lowest_offer` and `Cardmarket` all read `CM`. */
function pokoListMarketTag(market) {
  const key = cleanText(market).toLowerCase().replace(/[^a-z]/g, '');
  for (const [name, tag] of Object.entries(POKO_LIST_MARKETS)) {
    if (key.startsWith(name)) return tag;
  }
  return key.slice(0, 4).toUpperCase();
}

/**
 * Two decimals and nothing between the digits: the design writes `€9.40` and `51.30 DKK`,
 * and D000014 keeps a thousands separator out of the site's numbers either way.
 */
function pokoListFixed(value) {
  const amount = Number(value);
  return Number.isFinite(amount) ? amount.toFixed(2) : '';
}

/** The mark the site puts on an amount in a currency, the number already a string. */
function pokoListMoney(shown, code) {
  if (code === 'EUR') return `€${shown}`;
  if (code === 'USD') return `$${shown}`;
  return code ? `${shown} ${code}` : shown;
}

/** A price one market states, in that market's own currency, printed as the site prints it. */
function pokoListFiat(amount, currency) {
  const shown = pokoListFixed(amount);
  return shown ? pokoListMoney(shown, cleanText(currency).toUpperCase()) : '';
}

/** A PKN price in the reader's money, at the same two decimals the list's own money keeps. */
function pokoListFiatFromPkn(pkn, currency) {
  const code = cleanText(currency).toUpperCase();
  const money = moneyFromPkn(pkn, code === 'PKN' ? 'EUR' : code);
  return money?.amount ? pokoListMoney(money.amount, money.currency) : '';
}

function pokoListSide(side) {
  const amount = Number(side?.amount);
  if (!Number.isFinite(amount) || amount <= 0) return '';
  const tag = pokoListMarketTag(side.market);
  return `${tag ? `${tag} ` : ''}${pokoListFiat(amount, side.currency)}`;
}

/**
 * The ranked list an assistant answer carries, or `null`. A block that is not
 * well-formed — another version, a variant the web cannot draw, no row with a
 * name — is no block at all, so the answer falls back to its plain text bubble.
 * `windows` and `query` are what says whether the list may be reloaded: an empty
 * `windows` is a block the web reads once, and draws the static pill for.
 */
export function pokoListBlock(event) {
  const list = event?.metadata?.kind === 'ranked_list' ? event.metadata.list : null;
  if (!list || typeof list !== 'object') return null;
  if (Number(list.v) !== POKO_LIST_V) return null;
  const variant = cleanText(list.variant);
  if (!POKO_LIST_VARIANTS.includes(variant)) return null;
  const header = list.header && typeof list.header === 'object' ? list.header : {};
  const rows = (Array.isArray(list.rows) ? list.rows : [])
    .filter((row) => row && typeof row === 'object' && cleanText(row.name));
  if (!rows.length) return null;
  return {
    variant,
    title: cleanText(header.title),
    // The pill says what the numbers were measured over: the window when the
    // block gives one, else the basis it states.
    window: cleanText(header.window || list.window || header.basis || list.basis),
    footnote: cleanText(list.footnote?.text ?? list.footnote),
    windows: pokoListWindows(list.windows),
    query: list.query && typeof list.query === 'object' ? list.query : null,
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

/** The block's share of an event fingerprint: which rows it draws, not only that it has one. */
function pokoListFingerprint(event) {
  const list = pokoListBlock(event);
  if (!list) return '';
  const rows = list.rows.map((row) => [
    cleanText(row.cardId),
    cleanText(row.name),
    cleanText(row.cardNumber),
    cleanText(row.chip?.pct),
  ].join('|')).join(',');
  return `${list.variant}:${list.rows.length}:${rows}`;
}

/**
 * The two prices of a price-gain row. The block stores PKN, so the reader's own
 * display currency and unit decide how they read: PKN digits when they prefer
 * PKN or their currency is not known yet, fiat at two decimals otherwise. An
 * empty string is a side the row does not have.
 */
export function pokoListGainLine(gain, { currency = '', preferPkn = false } = {}) {
  const side = (value) => {
    const amount = Number(value);
    if (!Number.isFinite(amount) || amount <= 0) return '';
    return preferPkn || !currency ? formatPkn(amount) : pokoListFiatFromPkn(amount, currency);
  };
  return { from: side(gain?.from), to: side(gain?.to) };
}

/**
 * The two sides of a spread row, each in its own market's currency and never
 * converted. A side the block does not give comes back empty, so the row prints
 * the one price it has.
 */
export function pokoListSpreadLine(buy, sell) {
  return { buy: pokoListSide(buy), sell: pokoListSide(sell) };
}

/**
 * Metadata for the assistant row a send builds from its own answer. A reply that
 * carries the list block must keep it on that row, or the ranked rows would only
 * appear on the next poll.
 */
export function pokoAnswerMetadata(result) {
  const base = result?.metadata && typeof result.metadata === 'object' ? result.metadata : null;
  const list = result?.list && typeof result.list === 'object' ? result.list : base?.list;
  if (!list) return base;
  return { ...(base || {}), kind: 'ranked_list', list };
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
