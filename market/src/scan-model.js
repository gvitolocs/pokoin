// Scan desk row model: pure functions over server rows so the reducer can be
// tested without React. Spec: docs/SCAN_LISTING_WORKFLOW.md.

export const CONDITIONS = ['NM', 'SP', 'MP', 'PL', 'Poor'];
export const LANGUAGES = ['EN', 'IT', 'FR', 'DE', 'ES', 'JP', 'PT', 'NL', 'PL', 'RU', 'KO', 'ZH', 'ZHT', 'ID', 'TH', 'VI'];
export const FINISHES = [
  { value: 'standard', label: 'Standard' },
  { value: 'holo', label: 'Holo' },
  { value: 'reverse', label: 'Reverse' },
  { value: 'stamped', label: 'Stamped' },
  { value: 'promo', label: 'Promo' },
  { value: 'other', label: 'Other' },
];

/** Common divider capacities for a box stack (BCW-style separators). */
export const STACK_SIZES = Object.freeze([1, 5, 10, 20, 25, 40, 50, 60, 80, 100]);

export const DEFAULTS = Object.freeze({
  game: 'pokemon',
  language: 'EN',
  condition: 'NM',
  foilState: 'standard',
  firstEdition: false,
  signed: false,
  altered: false,
  location: '',
  /** Stack index inside the box (divider section). */
  stack: 1,
  /** Cards per stack. Size 1 = one card per divider; Position is hidden. */
  stackSize: 1,
  /** Position inside the current stack (1..stackSize). */
  startPosition: 1,
  quantity: 1,
  // Scan Desk never merges repeats; the key stays for legacy batch snapshots.
  mergeRepeats: false,
});

const PHONE_LOST_MS = 12_000;
const SCANNING_MS = 20_000;

/** Upsert rows by id; a row only replaces one with a lower `seq`. */
export function applyItems(rows, items) {
  let next = rows;
  for (const item of items || []) {
    if (!item || !item.id) continue;
    const current = next[item.id];
    if (current && Number(current.seq) >= Number(item.seq)) continue;
    if (next === rows) next = { ...rows };
    next[item.id] = item;
  }
  return next;
}

/** Queue order: physical scan order (fractional positions for copies). */
export function orderedRows(rows) {
  return Object.values(rows || {}).sort((a, b) => Number(a.position) - Number(b.position));
}

function snapStackSize(snap = {}) {
  return Math.max(1, Math.min(9999, Math.trunc(Number(snap.stackSize)) || 1));
}

function snapStack(snap = {}) {
  return Math.max(1, Math.min(9999, Math.trunc(Number(snap.stack)) || 1));
}

function snapPos(snap = {}) {
  return Math.max(1, Math.min(9999, Math.trunc(Number(snap.startPosition)) || 1));
}

/** Absolute card index → { stack, position } for a fixed stack size. */
export function indexToStackPos(index, stackSize) {
  const size = Math.max(1, Math.trunc(Number(stackSize)) || 1);
  const i = Math.max(1, Math.trunc(Number(index)) || 1);
  if (size === 1) return { stack: i, position: 1 };
  const stack = Math.floor((i - 1) / size) + 1;
  const position = ((i - 1) % size) + 1;
  return { stack, position };
}

/** { stack, position } → absolute index for a fixed stack size. */
export function stackPosToIndex(stack, position, stackSize) {
  const size = Math.max(1, Math.trunc(Number(stackSize)) || 1);
  const s = Math.max(1, Math.trunc(Number(stack)) || 1);
  const p = Math.max(1, Math.trunc(Number(position)) || 1);
  // Size 1: stack is the divider index. Legacy flat counters lived in
  // startPosition only (stack defaulted to 1) — take the larger.
  if (size === 1) return Math.max(s, Math.min(9999, p));
  return (s - 1) * size + Math.min(size, p);
}

/**
 * Slots inside a box: Location → Stack (divider) → Position.
 * Each row's capture-time snapshot supplies stack, stackSize, and startPosition.
 * Quantity claims consecutive positions; overflowing a stack spills into the next.
 * Mirrors `pokoin-rust/crates/external/src/scan_store.rs` listing locations.
 *
 * `occupiedAbs` (Map of bare box → last absolute index already taken in live
 * inventory) seeds the counter so a late-assigned location continues after
 * stock already in that box, instead of restarting at ·1.
 */
export function boxSlots(list, { occupiedAbs = null } = {}) {
  const counters = new Map(); // loc -> last absolute index used
  if (occupiedAbs instanceof Map) {
    for (const [loc, abs] of occupiedAbs) {
      const n = Math.trunc(Number(abs)) || 0;
      if (loc && n > 0) counters.set(String(loc), n);
    }
  }
  const sizes = new Map(); // loc -> stackSize in force (last seen)
  const slots = new Map();
  for (const row of list || []) {
    const loc = String(row.location ?? '').trim();
    if (!loc) continue;
    const snap = row.defaultsSnapshot || {};
    const size = snapStackSize(snap);
    sizes.set(loc, size);
    const anchor = stackPosToIndex(snapStack(snap), snapPos(snap), size);
    const startAbs = Math.max((counters.get(loc) || 0) + 1, anchor);
    const endAbs = startAbs + (Number(row.quantity) || 1) - 1;
    const start = indexToStackPos(startAbs, size);
    const end = indexToStackPos(endAbs, size);
    const filledStack = size > 1 && (end.stack > start.stack || end.position === size);
    slots.set(row.id, {
      stack: start.stack,
      start: start.position,
      end: end.position,
      endStack: end.stack,
      stackSize: size,
      filledStack,
      absStart: startAbs,
      absEnd: endAbs,
    });
    counters.set(loc, endAbs);
  }
  return slots;
}

/**
 * Occupied top position per stack from `boxSlots` output: the highest position
 * this batch takes inside each stack. A stack a slot only passes through
 * (a quantity spilling over the divider) is full.
 */
export function stackOccupancyFromSlots(slots) {
  const tops = new Map();
  const walk = (slot) => {
    if (!slot) return;
    const size = Math.max(1, Math.trunc(Number(slot.stackSize)) || 1);
    const from = Math.max(1, Math.trunc(Number(slot.stack)) || 1);
    const to = Math.max(from, Math.min(9999, Math.trunc(Number(slot.endStack ?? slot.stack)) || from));
    for (let s = from; s <= to; s += 1) {
      const top = s < to ? size : Math.min(size, Math.trunc(Number(slot.end)) || size);
      if (top > (tops.get(s) || 0)) tops.set(s, top);
    }
  };
  if (slots instanceof Map) for (const slot of slots.values()) walk(slot);
  else for (const slot of slots || []) walk(slot);
  return tops;
}

/**
 * Where the next card goes: the first stack at or after `fromStack` with a free
 * position, and that position — one after the highest position already taken
 * there. `occupied` is what the box holds: one Map (or an array of Maps, e.g.
 * the stock in the box plus this batch) of stack number → highest occupied
 * position. A stack whose top reaches `stackSize` is full, so the cursor walks
 * on (41 → 42 → …) and never restarts a stack at position 1 behind cards that
 * are already in it. Stops at stack 9999.
 */
export function nextFreeStackPosition(occupied, stackSize = 1, fromStack = 1) {
  const size = Math.max(1, Math.min(9999, Math.trunc(Number(stackSize)) || 1));
  const tops = new Map();
  const sources = Array.isArray(occupied) ? occupied : [occupied];
  for (const source of sources) {
    if (!source) continue;
    const entries = source instanceof Map ? source.entries() : Object.entries(source);
    for (const [stack, position] of entries) {
      const s = Math.trunc(Number(stack)) || 0;
      const top = Math.min(size, Math.trunc(Number(position)) || 0);
      if (s < 1 || top < 1 || top <= (tops.get(s) || 0)) continue;
      tops.set(s, top);
    }
  }
  const first = Math.max(1, Math.min(9999, Math.trunc(Number(fromStack)) || 1));
  for (let s = first; s <= 9999; s += 1) {
    const top = tops.get(s) || 0;
    if (top < size) return { stack: s, startPosition: top + 1, stackSize: size };
  }
  return { stack: 9999, startPosition: size, stackSize: size };
}

/**
 * Next free cursor per location: { stack, startPosition, stackSize }.
 * With stackSize 1, position stays 1 and stack advances each card.
 *
 * `occupancy` (Map of bare box → stack → highest occupied position, from the
 * stock already in the box) is searched together with this batch, so rolling
 * past a filled divider lands after the cards waiting in the next stack.
 */
export function nextBoxPositions(list, { occupiedAbs = null, occupancy = null } = {}) {
  const next = new Map();
  const slots = boxSlots(list, { occupiedAbs });
  const lastByLoc = new Map();
  const slotsByLoc = new Map();
  for (const row of list || []) {
    const loc = String(row.location ?? '').trim();
    if (!loc) continue;
    const slot = slots.get(row.id);
    if (!slot) continue;
    lastByLoc.set(loc, slot);
    if (!slotsByLoc.has(loc)) slotsByLoc.set(loc, []);
    slotsByLoc.get(loc).push(slot);
  }
  for (const [loc, slot] of lastByLoc) {
    const size = slot.stackSize || 1;
    const candidate = indexToStackPos(slot.absEnd + 1, size);
    const cursor = nextFreeStackPosition(
      [occupancy instanceof Map ? occupancy.get(loc) : null, stackOccupancyFromSlots(slotsByLoc.get(loc))],
      size,
      candidate.stack,
    );
    next.set(loc, {
      stack: cursor.stack,
      startPosition: cursor.startPosition,
      stackSize: size,
      nextAbs: stackPosToIndex(cursor.stack, cursor.startPosition, size),
    });
  }
  return next;
}

/**
 * Suggested stack/position when the seller switches box (or opens a batch).
 * stored may be a number (legacy absolute) or { stack, startPosition }.
 */
export function suggestedStartPosition({
  stored,
  current = 1,
  locationChanged = false,
} = {}) {
  if (!locationChanged) return null;
  let hint = 0;
  if (stored && typeof stored === 'object') {
    hint = stackPosToIndex(stored.stack || 1, stored.startPosition || 1, stored.stackSize || 1);
  } else {
    hint = Math.trunc(Number(stored)) || 0;
  }
  const now = Math.max(1, Math.trunc(Number(current)) || 1);
  if (hint < 1 || hint === now) return null;
  return Math.min(9999, hint);
}

/** Suggested full cursor (stack + position) when switching boxes. */
export function suggestedStackCursor({
  stored,
  currentStack = 1,
  currentPosition = 1,
  stackSize = 1,
  locationChanged = false,
} = {}) {
  if (!locationChanged) return null;
  const size = Math.max(1, Math.trunc(Number(stackSize)) || 1);
  let hintStack = 0;
  let hintPos = 0;
  if (stored && typeof stored === 'object') {
    hintStack = Math.trunc(Number(stored.stack)) || 0;
    hintPos = Math.trunc(Number(stored.startPosition)) || 0;
  } else {
    const abs = Math.trunc(Number(stored)) || 0;
    if (abs >= 1) {
      const cur = indexToStackPos(abs, size);
      hintStack = cur.stack;
      hintPos = cur.position;
    }
  }
  const nowS = Math.max(1, Math.trunc(Number(currentStack)) || 1);
  const nowP = Math.max(1, Math.trunc(Number(currentPosition)) || 1);
  if (hintStack < 1) return null;
  if (hintStack === nowS && hintPos === nowP) return null;
  return {
    stack: Math.min(9999, hintStack),
    startPosition: size === 1 ? 1 : Math.min(size, Math.max(1, hintPos || 1)),
  };
}

/**
 * Suffix beside the box name.
 * stackSize 1 → `·2` (stack only). Larger → `·2·5` / `·2·5-7`.
 */
export function slotText(slot) {
  if (!slot) return '';
  const size = slot.stackSize || 1;
  if (size === 1) {
    const a = slot.stack || slot.start;
    const b = slot.endStack || slot.stack || slot.end;
    return b > a ? `·${a}-${b}` : `·${a}`;
  }
  const stack = slot.stack || 1;
  if ((slot.endStack || stack) !== stack) {
    return `·${stack}·${slot.start}–${slot.endStack}·${slot.end}`;
  }
  return `·${stack}·${slot.start}${slot.end > slot.start ? `-${slot.end}` : ''}`;
}

/** True when this slot closed out a divider stack (size > 1). */
export function slotFilledStack(slot) {
  return Boolean(slot && slot.filledStack);
}

/** The highest stack this slot closed out: what the "stack full" toast names. */
export function slotFilledStackNumber(slot) {
  if (!slotFilledStack(slot)) return 0;
  const endStack = slot.endStack || slot.stack || 1;
  return slot.end === (slot.stackSize || 1) ? endStack : Math.max(1, endStack - 1);
}

/** Rows the seller works with: merged repeats live inside their head's qty. */
export function queueRows(rows) {
  return orderedRows(rows).filter((row) => row.status === 'active' || row.status === 'submitted');
}

/**
 * What the desk renders: the queue newest first, so the card just scanned is at
 * the top. Display only — `orderedRows` / `queueRows` stay the storage, slot and
 * submit order. A copy with a fractional position stays next to its original.
 * A repeat never moves to the top: merging raises the head row's quantity and
 * the head keeps the place its `position` gave it.
 */
export function newestFirst(rows) {
  return queueRows(rows).reverse();
}

export function stackKey(row = {}) {
  return [
    String(row.cardId ?? row.card_id ?? ''),
    row.condition || '',
    row.language || '',
    row.foilState ?? row.foil_state ?? '',
    (row.firstEdition ?? row.first_edition) ? '1' : '0',
    row.signed ? '1' : '0',
    row.altered ? '1' : '0',
    row.graded ? '1' : '0',
    row.gradingCompany ?? row.grading_company ?? '',
    row.grade ?? '',
    String(row.location ?? '').trim().toLowerCase(),
  ].join('|');
}

/**
 * Same reasons as `scan_connect::submit_problem`. `priced`: the row is priced
 * on load (its own pricing choice, else the batch's group or strategy), so
 * with no price it is listed paused instead of blocking the submit. A boolean
 * for every row, or `(row) => boolean` per row.
 */
export function rowProblem(row, { intent = 'list', priced = false } = {}) {
  if (!row || row.status !== 'active') return '';
  if (!/^\d+$/.test(String(row.cardId || ''))) return 'no_printing';
  if ((row.recognitionState === 'ambiguous' || row.recognitionState === 'unmatched') && !row.reviewed) {
    return 'needs_review';
  }
  if (row.graded && (!row.gradingCompany || !row.grade)) return 'grading_incomplete';
  if (intent !== 'collection' && intent !== 'safe' && !(typeof priced === 'function' ? priced(row) : priced)) {
    const price = Number(row.pricePkn);
    if (row.pricePkn == null || !Number.isFinite(price) || price <= 0) return 'no_price';
  }
  return '';
}

export const PROBLEM_LABEL = {
  no_printing: 'Pick a printing',
  needs_review: 'Check match',
  grading_incomplete: 'Grading details',
  no_price: 'Needs a price',
};

export function batchCounts(rows, { intent = 'list', priced = false, displayed = false } = {}) {
  const counts = { rows: 0, cards: 0, needsReview: 0, noPrinting: 0, noPrice: 0, blocked: 0, merged: 0 };
  const all = rows || {};
  for (const row of Object.values(all)) {
    // A repeat only counts while the row it was merged into is still in the batch.
    if (row.status === 'merged' && all[row.mergedInto]?.status === 'active') counts.merged += 1;
    const visible = displayed
      ? (row.status === 'active' || row.status === 'submitted')
      : row.status === 'active';
    if (!visible) continue;
    counts.rows += 1;
    counts.cards += Number(row.quantity) || 0;
    if (row.status !== 'active') continue;
    const problem = rowProblem(row, { intent, priced });
    if (problem) counts.blocked += 1;
    if (problem === 'needs_review') counts.needsReview += 1;
    if (problem === 'no_printing') counts.noPrinting += 1;
    if (problem === 'no_price') counts.noPrice += 1;
  }
  counts.ready = counts.rows > 0 && counts.blocked === 0;
  return counts;
}

/**
 * What the batch is worth, in PKN. One row carries one price for every target,
 * so the total is the value of the physical cards: Pokoin and CardTrader both on
 * never doubles it. Merged children are not counted, their quantity lives in the
 * head row. Summed in integer hundredths and divided once, so a long queue does
 * not drift; a missing or null price is unknown, never zero.
 */
export function batchValue(rows) {
  let hundredths = 0;
  let pricedCards = 0;
  let unpricedCards = 0;
  let unpricedRows = 0;
  let cards = 0;
  for (const row of queueRows(rows)) {
    if (row.status !== 'active') continue;
    const quantity = Number(row.quantity) || 0;
    cards += quantity;
    const price = Number(row.pricePkn);
    if (row.pricePkn == null || !Number.isFinite(price) || price <= 0) {
      unpricedCards += quantity;
      unpricedRows += 1;
      continue;
    }
    hundredths += Math.round(price * 100) * quantity;
    pricedCards += quantity;
  }
  return { totalPkn: hundredths / 100, pricedCards, unpricedCards, unpricedRows, cards };
}

/** Validate an editable queue-row quantity without silently rounding/clamping it. */
export function quantityFieldCommit(row, raw) {
  const text = String(raw ?? '').trim();
  if (!/^\d{1,2}$/.test(text)) return { action: 'restore' };
  const quantity = Number(text);
  if (!Number.isInteger(quantity) || quantity < 1 || quantity > 99) return { action: 'restore' };
  if (quantity === Number(row?.quantity)) return { action: 'keep', quantity };
  return { action: 'set', quantity };
}

export function submitLabel(counts, { intent = 'list', targets } = {}) {
  const n = counts.cards;
  if (intent === 'collection') {
    return `Add ${n} card${n === 1 ? '' : 's'} to collection`;
  }
  if (intent === 'safe') {
    return `Add ${n} card${n === 1 ? '' : 's'} to Safe`;
  }
  const pokoin = !targets || targets.pokoin !== false;
  const cardtrader = targets?.cardtrader === true;
  if (pokoin && cardtrader) {
    return `Add ${n} card${n === 1 ? '' : 's'} to Pokoin + CardTrader`;
  }
  if (cardtrader && !pokoin) {
    return `Add ${n} card${n === 1 ? '' : 's'} to CardTrader`;
  }
  return `Add ${n} card${n === 1 ? '' : 's'} to Inventory`;
}

/** Index of the next row after `from` that blocks submit, wrapping once. */
export function nextAttentionIndex(list, from = -1, { intent = 'list', priced = false } = {}) {
  const n = list.length;
  for (let step = 1; step <= n; step += 1) {
    const i = (from + step + n) % n;
    if (rowProblem(list[i], { intent, priced })) return i;
  }
  return -1;
}

/** A merge toast is for a repeat that just arrived, not one replayed on reload. */
export const MERGE_TOAST_WINDOW_MS = 30_000;

function arrivedRecently(item, serverNowMs) {
  if (serverNowMs == null) return true;
  const at = Date.parse(item.receivedAt || item.createdAt || '');
  if (!Number.isFinite(at)) return true;
  return serverNowMs - at <= MERGE_TOAST_WINDOW_MS;
}

/**
 * What changed for the seller when a stream frame lands: new rows (scroll),
 * merges (the "Qty 1 → 2 · Undo" toast). The stream replays the whole batch
 * after a reload or reconnect, so a merge only toasts when the repeat reached
 * the server within MERGE_TOAST_WINDOW_MS of `serverNowMs`.
 */
export function frameEvents(before, items, { serverNowMs = null } = {}) {
  const events = [];
  for (const item of items || []) {
    const previous = before[item.id];
    if (!previous && item.status === 'merged' && item.mergedInto) {
      if (!arrivedRecently(item, serverNowMs)) continue;
      const head = items.find((row) => row.id === item.mergedInto) || before[item.mergedInto];
      const to = Number(head?.quantity) || 0;
      events.push({ type: 'merged', mergedId: item.id, headId: item.mergedInto, from: to - Number(item.quantity || 1), to });
    } else if (!previous && item.status === 'active') {
      events.push({ type: 'added', id: item.id, recognitionState: item.recognitionState });
    }
  }
  return events;
}

/** Session phase recomputed locally so "Connection lost" appears without a frame. */
export function sessionPhase(session, nowMs, serverOffsetMs = 0) {
  if (!session) return 'none';
  if (session.status === 'ended') return session.endReason === 'expired' ? 'expired' : 'completed';
  if (session.status === 'waiting') return 'waiting';
  const serverNow = nowMs + serverOffsetMs;
  const seen = session.phoneLastSeenAt ? Date.parse(session.phoneLastSeenAt) : 0;
  if (!seen || serverNow - seen >= PHONE_LOST_MS) return 'lost';
  if (session.phase === 'scanning' && serverNow - seen < SCANNING_MS) return 'scanning';
  return 'connected';
}

export function phaseText(phase, session) {
  switch (phase) {
    case 'waiting':
      return { tone: 'wait', text: 'Waiting for phone…' };
    case 'connected':
      return {
        tone: 'ok',
        text: `${session?.phoneLabel || 'Phone'} connected · disconnects after 10 min idle`,
      };
    case 'scanning':
      return { tone: 'ok', text: 'Scanning' };
    case 'lost':
      return { tone: 'warn', text: 'Connection lost — reconnecting' };
    case 'expired':
      return { tone: 'off', text: 'Session expired' };
    case 'completed':
      return { tone: 'off', text: 'Session completed' };
    default:
      return { tone: 'off', text: 'No session' };
  }
}


/** Location chip for defaults: box · stack [· position when stackSize > 1]. */
export function locationDefaultsText(d = DEFAULTS) {
  const loc = String(d.location || '').trim();
  if (!loc) return '';
  const size = Math.max(1, Math.trunc(Number(d.stackSize)) || 1);
  const stack = Math.max(1, Math.trunc(Number(d.stack)) || 1);
  if (size === 1) return `${loc}·${stack}`;
  const pos = Math.max(1, Math.trunc(Number(d.startPosition)) || 1);
  return `${loc}·${stack}·${pos}`;
}

export function defaultsLabel(d = DEFAULTS) {
  const finish = FINISHES.find((f) => f.value === d.foilState);
  return [
    d.language,
    d.condition,
    finish && d.foilState !== 'standard' ? finish.label : '',
    d.firstEdition ? '1st Ed.' : '',
    d.signed ? 'Signed' : '',
    d.altered ? 'Altered' : '',
    d.location ? locationDefaultsText(d) : '',
  ].filter(Boolean).join(' · ');
}

export function cycleFinish(value, dir = 1, finishes = FINISHES) {
  const list = Array.isArray(finishes) && finishes.length ? finishes : FINISHES;
  const i = list.findIndex((f) => f.value === value);
  const n = list.length;
  return list[((i < 0 ? 0 : i) + dir + n) % n].value;
}

/** Scan-desk finish choices for a TCG: Pokémon keeps Reverse, other games Foil. */
export function scanFinishOptions(gameId = 'pokemon') {
  const id = String(gameId || 'pokemon');
  if (id === 'pokemon') return FINISHES;
  return [
    { value: 'standard', label: 'Non-foil' },
    { value: 'foil', label: 'Foil' },
  ];
}

/** Pokémon Reverse on another game is that game's foil. */
export function normalizeScanFinish(foilState, gameId = 'pokemon') {
  const finish = String(foilState || 'standard').toLowerCase();
  if (String(gameId || 'pokemon') === 'pokemon') return finish || 'standard';
  if (finish === 'reverse' || finish === 'holo' || finish === 'foil') return 'foil';
  return 'standard';
}

/** Candidate printings for a row: scanner hits first, then the chosen card. */
export function candidateList(row) {
  const list = (row?.recognition?.candidates || []).map((c) => ({ ...c }));
  if (row?.cardId && !list.some((c) => c.cardId === row.cardId)) {
    list.unshift({ cardId: row.cardId, name: row.cardName, setName: row.setName, number: row.collectorNumber, score: null });
  }
  return list;
}

export function stepCandidate(row, dir) {
  const list = candidateList(row);
  if (list.length < 2) return '';
  const i = Math.max(0, list.findIndex((c) => c.cardId === row.cardId));
  return list[(i + dir + list.length) % list.length].cardId;
}

/** Digit typing into a quantity buffer: "1" then "2" → 12, capped at 99. */
export function typeQuantity(buffer, digit) {
  const next = `${buffer || ''}${digit}`.replace(/^0+/, '').slice(-2);
  const n = Number(next);
  return { buffer: next, quantity: n >= 1 && n <= 99 ? n : null };
}

export function newSubmitKey() {
  if (typeof crypto !== 'undefined' && crypto.randomUUID) return crypto.randomUUID();
  return `${Date.now()}-${Math.random().toString(36).slice(2)}`;
}

/** Per-key network serialization for scan-item patches: run N+1 starts only
 * after run N's response landed, so the server sees intent order even when a
 * handler is slow (patchItem awaits a card lookup before mutating). Without
 * this, "switch version" and the follow-up price suggestion can commit in the
 * wrong order and the card-change price clear wipes the fresh suggestion. */
export function createPatchChain() {
  const tails = new Map();
  return (key, run) => {
    const prev = tails.get(key) || Promise.resolve();
    const next = prev.catch(() => {}).then(run);
    tails.set(key, next);
    Promise.resolve(next).catch(() => {}).then(() => {
      if (tails.get(key) === next) tails.delete(key);
    });
    return next;
  };
}
