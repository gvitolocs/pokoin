/**
 * Pure statistics helpers for decks: cost curve, colour/kind counts,
 * seeded opening-hand shuffle, and exact hypergeometric draw odds.
 */

function lookupCard(item, index) {
  if (!index) return item;
  if (index.byKey instanceof Map) {
    return index.byKey.get(item.key)
      || (index.byCardId instanceof Map ? index.byCardId.get(String(item.cardId)) : null)
      || item;
  }
  if (index instanceof Map) {
    return index.get(item.key) || item;
  }
  if (typeof index === 'object') {
    return index[item.key] || (item.cardId != null ? index[item.cardId] : null) || item;
  }
  return item;
}

function playableItems(deck, { excludeSections = ['bench', 'side', 'sideboard'] } = {}) {
  const skip = new Set((excludeSections || []).map((s) => String(s).toLowerCase()));
  const out = [];
  for (const item of Array.isArray(deck?.items) ? deck.items : []) {
    const qty = Math.max(0, Math.trunc(Number(item?.qty) || 0));
    if (qty <= 0) continue;
    const sec = String(item?.section || 'main').toLowerCase();
    if (skip.has(sec)) continue;
    out.push({ item, qty, section: sec });
  }
  return out;
}

/**
 * Cost curve with buckets 0..7 (index 7 holds costs >= 7).
 */
export function costCurve(deck, index, opts = {}) {
  const buckets = [0, 0, 0, 0, 0, 0, 0, 0];
  let total = 0;
  let weighted = 0;
  let withCost = 0;

  for (const { item, qty } of playableItems(deck, opts)) {
    const card = lookupCard(item, index);
    total += qty;
    const raw = card?.cost;
    if (raw === null || raw === undefined || raw === '') continue;
    const c = Number(raw);
    if (!Number.isFinite(c) || c < 0) continue;
    const slot = Math.min(7, Math.trunc(c));
    buckets[slot] += qty;
    weighted += c * qty;
    withCost += qty;
  }

  return {
    buckets,
    labels: ['0', '1', '2', '3', '4', '5', '6', '7+'],
    total,
    withCost,
    avgCost: withCost > 0 ? weighted / withCost : 0,
  };
}

/**
 * Colour counts across playable cards (a dual-colour card adds qty to each colour).
 */
export function colourBreakdown(deck, index, opts = {}) {
  const counts = {};
  for (const { item, qty } of playableItems(deck, opts)) {
    const card = lookupCard(item, index);
    const cols = Array.isArray(card?.colors)
      ? card.colors
      : (Array.isArray(card?.colours) ? card.colours : []);
    if (!cols.length) {
      counts.Colorless = (counts.Colorless || 0) + qty;
      continue;
    }
    for (const c of cols) {
      const label = String(c || '').trim();
      if (!label) continue;
      counts[label] = (counts[label] || 0) + qty;
    }
  }
  return counts;
}

/**
 * Card kind counts across playable cards.
 */
export function kindBreakdown(deck, index, opts = {}) {
  const counts = {};
  for (const { item, qty } of playableItems(deck, opts)) {
    const card = lookupCard(item, index);
    const kind = String(card?.kind || 'other').trim().toLowerCase() || 'other';
    counts[kind] = (counts[kind] || 0) + qty;
  }
  return counts;
}

export function deckStats(deck, index, opts = {}) {
  const curve = costCurve(deck, index, opts);
  const colours = colourBreakdown(deck, index, opts);
  const kinds = kindBreakdown(deck, index, opts);
  return {
    count: curve.total,
    curve,
    colours,
    kinds,
    avgCost: curve.avgCost,
  };
}

function hashSeed(seed) {
  if (typeof seed === 'number' && Number.isFinite(seed)) return seed >>> 0;
  const s = String(seed ?? 'pokoin');
  let h = 2166136261 >>> 0;
  for (let i = 0; i < s.length; i += 1) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

/** Mulberry32 deterministic PRNG returning floats in [0, 1). */
export function createRng(seed = 1) {
  let a = hashSeed(seed);
  return function next() {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

export function shuffle(list, seed = 1) {
  const out = list.slice();
  const rng = typeof seed === 'function' ? seed : createRng(seed);
  for (let i = out.length - 1; i > 0; i -= 1) {
    const j = Math.floor(rng() * (i + 1));
    const tmp = out[i];
    out[i] = out[j];
    out[j] = tmp;
  }
  return out;
}

/**
 * Draw an opening hand from the playable deck using a deterministic seed.
 */
export function drawOpeningHand(deck, index, {
  size = 7,
  seed = 1,
  excludeSections = ['bench', 'side', 'sideboard', 'leader', 'hero', 'legend', 'base', 'avatar', 'commander', 'extra', 'eggs', 'resource', 'ap', 'ride', 'lb', 'evolve', 'material', 'atlas', 'battlefields'],
} = {}) {
  const pool = [];
  for (const { item, qty } of playableItems(deck, { excludeSections })) {
    const card = lookupCard(item, index);
    for (let i = 0; i < qty; i += 1) pool.push(card);
  }
  const deckOrder = shuffle(pool, seed);
  const handSize = Math.max(0, Math.min(deckOrder.length, Math.trunc(Number(size) || 0)));
  return {
    hand: deckOrder.slice(0, handSize),
    library: deckOrder.slice(handSize),
    deckSize: deckOrder.length,
    seed,
  };
}

/**
 * Exact hypergeometric probability of drawing at least `minHits` copies
 * (default 1) out of `copies` successes when drawing `drawn` cards without
 * replacement from a deck of `deckSize`.
 */
export function hypergeometricAtLeastOne(deckSize, copies, drawn) {
  const N = Math.trunc(Number(deckSize) || 0);
  const K = Math.trunc(Number(copies) || 0);
  const n = Math.trunc(Number(drawn) || 0);
  if (N <= 0 || K <= 0 || n <= 0) return 0;
  if (K >= N) return 1;
  if (n >= N) return 1;
  if (n > N - K) return 1;

  // Compute P(X = 0) = prod_{i=0..n-1} (N - K - i) / (N - i) without factorials.
  let miss = 1;
  for (let i = 0; i < n; i += 1) {
    miss *= (N - K - i) / (N - i);
  }
  return Math.max(0, Math.min(1, 1 - miss));
}

/**
 * Exact probability of drawing at least one of `copies` by turn `turn`.
 * Default assumes opening hand of 7, plus 1 draw per turn after turn 1
 * (pass `onDraw: true` or `firstTurnDraw: 1` if a draw happens on turn 1).
 */
export function drawChanceByTurn(deckSize, copies, turn = 1, {
  openingHand = 7,
  onDraw = false,
  drawsPerTurn = 1,
  firstTurnDraw = 0,
} = {}) {
  const t = Math.max(1, Math.trunc(Number(turn) || 1));
  const drawn = Math.max(0, Math.trunc(Number(openingHand) || 0))
    + Math.max(0, Math.trunc(Number(firstTurnDraw) || 0))
    + (onDraw ? 1 : 0)
    + (t - 1) * Math.max(0, Math.trunc(Number(drawsPerTurn) || 0));
  return hypergeometricAtLeastOne(deckSize, copies, drawn);
}
