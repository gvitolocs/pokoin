/** Pure valuation and share-encoding helpers for the Live Trade Safe desk. */

export const SAFE_CONDITIONS = ['NM', 'SP', 'MP', 'PL', 'Poor'];
export const SAFE_LANGUAGES = ['EN', 'IT', 'JP', 'FR', 'DE', 'ES', 'PT', 'KO', 'ZH'];
export const TRADE_PCT_PRESETS = [100, 90, 85, 80, 75];

/** Unit trade valuation in PKN: custom override wins over live market comp. */
export function effectiveUnitPkn(row = {}, marketPkn = null) {
  const custom = Number(row?.tradeValuePkn);
  if (row?.tradeValuePkn != null && row?.tradeValuePkn !== '' && Number.isFinite(custom) && custom > 0) {
    return custom;
  }
  const live = Number(marketPkn ?? row?.marketPkn);
  if (Number.isFinite(live) && live > 0) return live;
  return 0;
}

/**
 * Summarize a two-sided live trade.
 * `tradePct` (1..100) scales "Their offer" (e.g. 80% trade-in at a card show;
 * 100% = straight even trade). Positive `deltaPkn` means they owe you cash/value;
 * negative means you owe them.
 */
export function summarizeLiveTrade(mySide = [], theirSide = [], { tradePct = 100 } = {}) {
  const pct = Math.min(100, Math.max(10, Math.round(Number(tradePct) || 100)));
  let myCards = 0;
  let myPkn = 0;
  for (const row of mySide || []) {
    const qty = Math.max(0, Math.trunc(Number(row?.quantity) || 0));
    myCards += qty;
    myPkn += qty * effectiveUnitPkn(row);
  }
  let theirCards = 0;
  let theirRawPkn = 0;
  for (const row of theirSide || []) {
    const qty = Math.max(0, Math.trunc(Number(row?.quantity) || 0));
    theirCards += qty;
    theirRawPkn += qty * effectiveUnitPkn(row);
  }
  const theirEffectivePkn = Math.round(theirRawPkn * (pct / 100) * 100) / 100;
  const myRounded = Math.round(myPkn * 100) / 100;
  const rawRounded = Math.round(theirRawPkn * 100) / 100;
  const deltaPkn = Math.round((myRounded - theirEffectivePkn) * 100) / 100;
  const direction = Math.abs(deltaPkn) < 0.5
    ? 'even'
    : (deltaPkn > 0 ? 'they_owe' : 'you_owe');
  return {
    myCards,
    myPkn: myRounded,
    theirCards,
    theirRawPkn: rawRounded,
    theirEffectivePkn,
    deltaPkn,
    absDeltaPkn: Math.abs(deltaPkn),
    direction,
    tradePct: pct,
  };
}

function compactRow(row) {
  return {
    c: String(row.cardId || ''),
    g: String(row.marketplaceGame || row.game || 'pokemon'),
    n: String(row.cardName || ''),
    s: String(row.setName || ''),
    k: String(row.collectorNumber || ''),
    i: String(row.cardImageUrl || row.imageUrl || ''),
    d: String(row.condition || 'NM'),
    l: String(row.language || 'EN'),
    f: String(row.foilState || 'standard'),
    q: Math.max(1, Math.trunc(Number(row.quantity) || 1)),
    v: effectiveUnitPkn(row) || 0,
  };
}

function expandRow(raw, prefix, idx) {
  return {
    key: `${prefix}-shared-${idx}-${raw.c || idx}`,
    cardId: String(raw.c || ''),
    marketplaceGame: String(raw.g || 'pokemon'),
    cardName: String(raw.n || 'Card'),
    setName: String(raw.s || ''),
    collectorNumber: String(raw.k || ''),
    cardImageUrl: String(raw.i || ''),
    condition: String(raw.d || 'NM'),
    language: String(raw.l || 'EN'),
    foilState: String(raw.f || 'standard'),
    quantity: Math.max(1, Math.trunc(Number(raw.q) || 1)),
    tradeValuePkn: Number(raw.v) > 0 ? Number(raw.v) : null,
    marketPkn: Number(raw.v) > 0 ? Number(raw.v) : 0,
  };
}

function toBase64Url(str) {
  const bytes = new TextEncoder().encode(str);
  let bin = '';
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

function fromBase64Url(token) {
  const padded = String(token || '').replace(/-/g, '+').replace(/_/g, '/');
  const pad = padded.length % 4 ? '='.repeat(4 - (padded.length % 4)) : '';
  const bin = atob(padded + pad);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i += 1) bytes[i] = bin.charCodeAt(i);
  return new TextDecoder().decode(bytes);
}

/** Encode a live trade snapshot into a URL-safe token for QR / link sharing. */
export function encodeTradeShare({ mySide = [], theirSide = [], tradePct = 100 } = {}) {
  const payload = {
    v: 1,
    p: Math.min(100, Math.max(10, Math.round(Number(tradePct) || 100))),
    m: (mySide || []).slice(0, 40).map(compactRow),
    t: (theirSide || []).slice(0, 40).map(compactRow),
  };
  return toBase64Url(JSON.stringify(payload));
}

/** Decode a shared live trade token; returns null on invalid input. */
export function decodeTradeShare(token) {
  if (!token || typeof token !== 'string') return null;
  try {
    const parsed = JSON.parse(fromBase64Url(token));
    if (!parsed || parsed.v !== 1) return null;
    return {
      tradePct: Math.min(100, Math.max(10, Math.round(Number(parsed.p) || 100))),
      mySide: Array.isArray(parsed.m) ? parsed.m.map((r, i) => expandRow(r, 'my', i)) : [],
      theirSide: Array.isArray(parsed.t) ? parsed.t.map((r, i) => expandRow(r, 'their', i)) : [],
    };
  } catch (_) {
    return null;
  }
}
