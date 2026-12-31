import { availableForAsk } from './cart-offer.js';
function listingStock(offer) {
  const raw = Number(offer?.quantityAvailable ?? offer?.quantity ?? offer?.stock ?? 1);
  return Number.isFinite(raw) && raw > 0 ? Math.trunc(raw) : 0;
}
import { PKN_USDT_PRICE, pknFromEur } from './pkn.js';

const CONDITION_TONE = {
  NM: 0,
  SP: 1,
  MP: 2,
  PL: 3,
  PO: 4,
};

function offerRank(offer) {
  const lang = String(offer?.language || '').trim().toUpperCase();
  const isEn = !lang || lang === 'EN' || lang === 'ENGLISH';
  const cond = String(offer?.condition || 'NM').trim().toUpperCase();
  const condRank = Object.prototype.hasOwnProperty.call(CONDITION_TONE, cond) ? CONDITION_TONE[cond] : 5;
  const isNm = condRank === 0;
  // Same preference tiers as pickCartOffer: EN NM -> EN other -> other NM -> rest.
  const tier = isEn ? (isNm ? 0 : 1) : (isNm ? 2 : 3);
  const price = Number(offer?.pricePkn) || Number.POSITIVE_INFINITY;
  return [tier, condRank, price];
}

function compareOffers(a, b) {
  const ra = offerRank(a);
  const rb = offerRank(b);
  for (let i = 0; i < ra.length; i += 1) {
    if (ra[i] !== rb[i]) return ra[i] - rb[i];
  }
  return 0;
}

/** Stable identifier for a row inside a competitive decklist. */
export function deckRowKey(row, index = 0) {
  const mkt = row?.marketplaceCardId ? `m-${row.marketplaceCardId}` : '';
  const cid = String(row?.cardId || '').trim();
  const setNum = `${String(row?.set || '').trim()}-${String(row?.num || '').trim()}`;
  const sec = String(row?.section || '').trim();
  return `${sec}:${mkt || cid || setNum || row?.name || 'card'}:${index}`;
}

/** Normalize a competitive decklist payload into ordered sections. */
export function normalizeDeckSections(payload) {
  if (!payload) return [];
  const raw = Array.isArray(payload.sections) && payload.sections.length > 0
    ? payload.sections.map((sec) => ({
      key: String(sec?.key || sec?.section || sec?.label || '').toLowerCase(),
      label: String(sec?.label || 'Cards'),
      cards: Array.isArray(sec?.cards) ? sec.cards : [],
    }))
    : [
      { key: 'pokemon', label: 'Pokémon', cards: payload.pokemon || [] },
      { key: 'trainer', label: 'Trainer', cards: payload.trainer || [] },
      { key: 'energy', label: 'Energy', cards: payload.energy || [] },
    ];
  let idx = 0;
  return raw
    .filter((sec) => sec.cards.length > 0)
    .map((sec) => {
      const cards = sec.cards.map((row) => {
        const key = deckRowKey(row, idx);
        idx += 1;
        return {
          ...row,
          _key: key,
          count: Math.max(1, Math.trunc(Number(row?.count) || 1)),
          marketplaceCardId: row?.marketplaceCardId ? String(row.marketplaceCardId) : '',
        };
      });
      const count = cards.reduce((sum, r) => sum + r.count, 0);
      return { ...sec, cards, count };
    });
}

/** Reference unit price in PKN from Limitless EUR/USD estimates (fallback when no live Pokoin price). */
export function deckRowRefPkn(row) {
  const eur = Number(row?.eurPrice);
  if (Number.isFinite(eur) && eur > 0) {
    const pkn = pknFromEur(eur);
    if (pkn > 0) return Math.max(1, Math.round(pkn));
  }
  const usd = Number(row?.usdPrice);
  if (Number.isFinite(usd) && usd > 0) {
    return Math.max(1, Math.round(usd / PKN_USDT_PRICE));
  }
  return 0;
}

/** Best known unit price in PKN for a decklist row (live Pokoin cheapest > Limitless market ref). */
export function deckRowUnitPrice(row, cheapestMap = {}, directPlanMap = {}) {
  const mid = String(row?.marketplaceCardId || '');
  const direct = mid ? directPlanMap[mid] : null;
  if (direct && direct.filledQty > 0 && direct.subtotalPkn > 0) {
    return {
      pkn: Math.max(1, Math.round(direct.subtotalPkn / direct.filledQty)),
      source: 'cart',
    };
  }
  const livePkn = mid ? Number(cheapestMap[mid]) : 0;
  if (Number.isFinite(livePkn) && livePkn > 0) {
    return { pkn: Math.round(livePkn), source: 'live' };
  }
  const refPkn = deckRowRefPkn(row);
  if (refPkn > 0) {
    return { pkn: refPkn, source: 'ref' };
  }
  return { pkn: 0, source: 'none' };
}

/**
 * Greedily allocate up to `needQty` copies of a card across cart-addable live listings,
 * preferring EN Near Mint -> EN other -> other NM -> rest, then cheapest PKN.
 */
export function allocateDeckOffers(needQty, listings = []) {
  const target = Math.max(1, Math.trunc(Number(needQty) || 1));
  const eligible = (listings || []).filter(availableForAsk).slice().sort(compareOffers);
  let remaining = target;
  const allocations = [];
  let subtotalPkn = 0;

  for (const offer of eligible) {
    if (remaining <= 0) break;
    const stock = listingStock(offer);
    if (stock <= 0) continue;
    const take = Math.min(remaining, stock);
    const unitPkn = Number(offer?.pricePkn) || 0;
    allocations.push({ offer, qty: take, unitPkn });
    subtotalPkn += unitPkn * take;
    remaining -= take;
  }

  const filledQty = target - remaining;
  return {
    allocations,
    filledQty,
    missingQty: remaining,
    subtotalPkn: Math.round(subtotalPkn),
    cheapestOffer: eligible[0] || null,
  };
}

/** Aggregate totals across all sections of a decklist. */
export function summarizeDeck(sections, cheapestMap = {}, directPlanMap = {}, deckMeta = null) {
  const allRows = (sections || []).flatMap((s) => s.cards || []);
  let totalCopies = 0;
  let uniqueCards = 0;
  let linkedCards = 0;
  let unlinkedCards = 0;
  let fullDeckPkn = 0;
  let pricedCopies = 0;
  let livePricedCopies = 0;
  let cartReadyCopies = 0;
  let cartReadyUnique = 0;
  let cartSubtotalPkn = 0;
  let sumUsd = 0;
  let sumEur = 0;

  for (const row of allRows) {
    const qty = Math.max(1, Math.trunc(Number(row.count) || 1));
    totalCopies += qty;
    uniqueCards += 1;
    if (row.marketplaceCardId) linkedCards += 1;
    else unlinkedCards += 1;

    const usd = Number(row.usdPrice);
    if (Number.isFinite(usd) && usd > 0) sumUsd += usd * qty;
    const eur = Number(row.eurPrice);
    if (Number.isFinite(eur) && eur > 0) sumEur += eur * qty;

    const unit = deckRowUnitPrice(row, cheapestMap, directPlanMap);
    if (unit.pkn > 0) {
      fullDeckPkn += unit.pkn * qty;
      pricedCopies += qty;
      if (unit.source === 'cart' || unit.source === 'live') livePricedCopies += qty;
    }

    const plan = row.marketplaceCardId ? directPlanMap[row.marketplaceCardId] : null;
    if (plan && plan.filledQty > 0) {
      const usable = Math.min(qty, plan.filledQty);
      cartReadyCopies += usable;
      cartReadyUnique += 1;
      cartSubtotalPkn += plan.subtotalPkn;
    }
  }

  const metaUsd = Number(deckMeta?.priceUsd);
  const metaEur = Number(deckMeta?.priceEur);
  return {
    totalCopies,
    uniqueCards,
    linkedCards,
    unlinkedCards,
    fullDeckPkn: Math.round(fullDeckPkn),
    pricedCopies,
    livePricedCopies,
    cartReadyCopies,
    cartReadyUnique,
    cartSubtotalPkn: Math.round(cartSubtotalPkn),
    priceUsd: Number.isFinite(metaUsd) && metaUsd > 0 ? metaUsd : Number(sumUsd.toFixed(2)),
    priceEur: Number.isFinite(metaEur) && metaEur > 0 ? metaEur : Number(sumEur.toFixed(2)),
  };
}

/** Standard plain-text decklist export (Limitless / PTCGL compatible). */
export function formatDecklistText(sections) {
  return (sections || [])
    .map((sec) => {
      const header = `${sec.label}: ${sec.count}`;
      const lines = (sec.cards || []).map((row) => {
        const suffix = [row.set, row.num].filter(Boolean).join(' ');
        return suffix ? `${row.count} ${row.name} ${suffix}` : `${row.count} ${row.name}`;
      });
      return [header, ...lines].join('\n');
    })
    .join('\n\n');
}

/** Suggested sell price in PKN based on pricing mode. */
export function computeSellPricePkn(row, mode = 'match', pctAdjust = 0) {
  const live = Number(row?.liveLowPkn) || 0;
  const ref = Number(row?.refPkn) || 0;
  let base = 0;
  if (mode === 'market') base = ref || live;
  else base = live || ref;
  if (base <= 0) return 0;

  let mult = 1;
  if (mode === 'undercut5') mult = 0.95;
  else if (mode === 'plus10') mult = 1.1;
  else if (mode === 'custom') mult = 1 + (Number(pctAdjust) || 0) / 100;

  return Math.max(1, Math.round(base * mult));
}

/** Build initial ScanDesk-style sell rows from a decklist payload. */
export function buildDeckSellRows(sections, cheapestMap = {}, defaults = {}) {
  const condition = String(defaults.condition || 'NM');
  const language = String(defaults.language || 'EN');
  const foilState = String(defaults.foilState || 'standard');
  const location = String(defaults.location || '');
  const priceMode = String(defaults.priceMode || 'match');
  const pctAdjust = Number(defaults.pctAdjust) || 0;

  const out = [];
  for (const sec of sections || []) {
    for (const row of sec.cards || []) {
      const mid = String(row.marketplaceCardId || '');
      const liveLowPkn = mid && Number(cheapestMap[mid]) > 0 ? Math.round(Number(cheapestMap[mid])) : 0;
      const refPkn = deckRowRefPkn(row);
      const draft = {
        key: row._key,
        section: sec.label,
        cardId: mid,
        matched: Boolean(mid),
        name: row.name || 'Card',
        set: row.set || '',
        num: row.num || '',
        scanUrl: row.scanUrl || '',
        marketplacePath: row.marketplacePath || '',
        qty: Math.max(1, Math.trunc(Number(row.count) || 1)),
        condition,
        language,
        foilState,
        location,
        liveLowPkn,
        refPkn,
        pricePkn: 0,
        priceTouched: false,
        included: Boolean(mid),
        status: 'draft', // draft | listing | listed | error
        error: '',
      };
      draft.pricePkn = computeSellPricePkn(draft, priceMode, pctAdjust);
      out.push(draft);
    }
  }
  return out;
}

const SELL_CONDITION_RANK = { NM: 0, SP: 1, MP: 2, PL: 3, PO: 4 };
const SELL_FINISH_RANK = { standard: 0, reverse: 1, holo: 2 };
const SELL_SORT_DEFAULT_DIR = {
  card: 'asc',
  qty: 'desc',
  condition: 'asc',
  language: 'asc',
  finish: 'asc',
  unit: 'desc',
  total: 'desc',
};

/**
 * Cycle table column sort state:
 * 1st click -> natural default direction (desc for numeric columns, asc for text/grade)
 * 2nd click -> opposite direction
 * 3rd click -> reset to original decklist order ({ key: '', dir: 'asc' })
 */
export function nextDeckSellSort(current, col) {
  const key = String(col || '');
  const def = SELL_SORT_DEFAULT_DIR[key] || 'asc';
  if (!key) return { key: '', dir: 'asc' };
  if (current?.key !== key) return { key, dir: def };
  if (current.dir === def) return { key, dir: def === 'asc' ? 'desc' : 'asc' };
  return { key: '', dir: 'asc' };
}

/**
 * Return a new sorted array of sell-desk rows without mutating the input.
 * Empty sortKey preserves original decklist order.
 */
export function sortDeckSellRows(rows, sortKey, sortDir = 'asc') {
  const list = Array.isArray(rows) ? rows : [];
  if (!sortKey || list.length < 2) return list;
  const mult = sortDir === 'desc' ? -1 : 1;
  const decorated = list.map((row, index) => ({ row, index }));

  decorated.sort((a, b) => {
    const ra = a.row;
    const rb = b.row;
    let cmp = 0;

    if (sortKey === 'card') {
      cmp = String(ra.name || '').localeCompare(String(rb.name || ''), undefined, { sensitivity: 'base' });
    } else if (sortKey === 'qty') {
      cmp = (Number(ra.qty) || 0) - (Number(rb.qty) || 0);
    } else if (sortKey === 'condition') {
      const ca = SELL_CONDITION_RANK[String(ra.condition || '').toUpperCase()] ?? 99;
      const cb = SELL_CONDITION_RANK[String(rb.condition || '').toUpperCase()] ?? 99;
      cmp = ca - cb;
    } else if (sortKey === 'language') {
      cmp = String(ra.language || '').localeCompare(String(rb.language || ''), undefined, { sensitivity: 'base' });
    } else if (sortKey === 'finish') {
      const fa = SELL_FINISH_RANK[String(ra.foilState || 'standard').toLowerCase()] ?? 99;
      const fb = SELL_FINISH_RANK[String(rb.foilState || 'standard').toLowerCase()] ?? 99;
      cmp = fa - fb;
    } else if (sortKey === 'unit') {
      cmp = (Number(ra.pricePkn) || 0) - (Number(rb.pricePkn) || 0);
    } else if (sortKey === 'total') {
      const ta = (Number(ra.qty) || 0) * (Number(ra.pricePkn) || 0);
      const tb = (Number(rb.qty) || 0) * (Number(rb.pricePkn) || 0);
      cmp = ta - tb;
    }

    if (cmp !== 0) return cmp * mult;
    const byName = String(ra.name || '').localeCompare(String(rb.name || ''), undefined, { sensitivity: 'base' });
    if (byName !== 0) return byName;
    return a.index - b.index;
  });

  return decorated.map((item) => item.row);
}

function normalizeSearchFold(value) {
  return String(value || '')
    .normalize('NFD')
    .replace(/[\u0300-\u036f]/g, '')
    .toLowerCase();
}

const FULL_ART_TERMS = [
  'full art',
  'full-art',
  'fullart',
  'ultra rare',
  'illustration rare',
  'special illustration',
  'special art',
  'art rare',
];

const EXPANSION_PRINTING_ALIASES = {
  fa: FULL_ART_TERMS,
  fullart: FULL_ART_TERMS,
  ir: ['illustration rare', 'art rare'],
  ar: ['art rare', 'illustration rare'],
  sir: ['special illustration', 'special art'],
  sar: ['special art', 'special illustration'],
  ur: ['ultra rare'],
  sr: ['secret rare', 'super rare'],
  hr: ['hyper rare', 'gold'],
  rr: ['double rare'],
  rh: ['reverse holo', 'reverse'],
  pb: ['poke ball'],
  mb: ['master ball'],
  aa: ['alt art', 'alternate art', 'special illustration', 'special art'],
  tg: ['trainer gallery'],
  gg: ['galarian gallery'],
  gold: ['gold', 'hyper rare'],
  pp: ['prize pack'],
};

function hasWholeWord(haystack, word) {
  const escaped = word.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  return new RegExp(`(?:^|[^a-z0-9])${escaped}(?:$|[^a-z0-9])`).test(haystack);
}

/**
 * Filter printing options by space-separated tokens across expansion name,
 * resolved set code, card number, rarity/variant, and card name.
 * Supports TCG collector shorthands like `fa` / `full art`, `ir`, `sir`, `ur`, `rh`, `pb`, `mb`.
 */
export function filterExpansionPrintings(options, query, resolveCode = null) {
  const list = Array.isArray(options) ? options : [];
  const raw = normalizeSearchFold(query).trim();
  if (!raw) return list;
  // Normalize two-word "full art" phrase to the same alias group as "fa".
  const normalized = raw.replace(/\bfull\s+art\b/g, 'fullart');
  const tokens = normalized.split(/\s+/).filter(Boolean);
  if (!tokens.length) return list;
  return list.filter((cand) => {
    const code = typeof resolveCode === 'function' ? resolveCode(cand) : (cand?.setCode || cand?.code || '');
    const haystack = normalizeSearchFold([
      code,
      cand?.set,
      cand?.number,
      cand?.rarity,
      cand?.name,
    ].filter(Boolean).join(' '));
    return tokens.every((tok) => {
      const alts = EXPANSION_PRINTING_ALIASES[tok];
      if (alts) {
        return alts.some((alt) => haystack.includes(alt)) || hasWholeWord(haystack, tok);
      }
      return haystack.includes(tok);
    });
  });
}

/** The live-price fields of a sell row from one `fetchCheapestPrices` entry. */
export function livePriceFields(price) {
  const pkn = Math.round(Number(price?.pkn) || 0);
  return pkn > 0
    ? { liveLowPkn: pkn, liveSource: price.provider === 'pokoin_native' ? 'pokoin' : 'cardtrader', liveCount: price.listingCount || 0, liveAt: price.updatedAt || '' }
    : { liveLowPkn: 0, liveSource: '', liveCount: 0, liveAt: '' };
}

/** The price a seller can compare with: `{ source, pkn }`, source `cardtrader`, `pokoin`, `reference` or ''. */
export function comparePrice(row) {
  if (row?.liveLowPkn > 0) return { source: row.liveSource || 'cardtrader', pkn: row.liveLowPkn };
  if (row?.refPkn > 0) return { source: 'reference', pkn: row.refPkn };
  return { source: '', pkn: 0 };
}

const SOURCE_NAMES = { cardtrader: 'CardTrader', pokoin: 'Pokoin', reference: 'Reference' };

/** Where the comparison price comes from, in lines for the hint. */
export function comparePriceHint(row, { time = (value) => value } = {}) {
  const { source, pkn } = comparePrice(row);
  if (!source) return [];
  const name = SOURCE_NAMES[source];
  if (source === 'reference') return [`${name} price from Limitless`, 'Nobody sells it right now', 'Click to use it'];
  const count = row.liveCount > 0 ? `${row.liveCount} listing${row.liveCount === 1 ? '' : 's'}` : '';
  const at = row.liveAt ? time(row.liveAt) : '';
  const standing = row.pricePkn > 0 ? (row.pricePkn <= pkn ? 'You are at or below it' : 'You are above it') : '';
  return [`Lowest on ${name}`, [count, at].filter(Boolean).join(' · '), standing, row.pricePkn === pkn ? '' : 'Click to use it'].filter(Boolean);
}
