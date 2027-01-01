/** Pure helpers for deck screens: currency labels, card images, virtual window math, and conversions. */

const CDN_BASE = 'https://cdn.pokoin.com/';
const EXCLUDED_COUNT_SECTIONS = new Set(['bench']);
const FAN_LEAD_KINDS = new Set(['leader', 'hero', 'legend']);
const FAN_LOW_KINDS = new Set(['energy', 'basic energy', 'land', 'basic land', 'rune', 'runes', 'resource']);

/** Full CDN image URL for a deck card row or relative CDN path. */
export function deckCardImageUrl(value) {
  const raw = typeof value === 'string' ? value : (value?.image || value?.imageUrl || value?.scanUrl || '');
  const clean = String(raw || '').trim();
  if (!clean) return '';
  if (clean.startsWith('data:') || clean.startsWith('blob:') || /^https?:\/\//i.test(clean) || clean.startsWith('/')) {
    return clean;
  }
  return `${CDN_BASE}${clean.replace(/^\/+/, '')}`;
}

/**
 * Format a deck price in PKN without ever showing bare PKN alone to a buyer
 * whose currency is not PKN.
 */
export function formatDeckMoney(pkn, { currency = 'EUR', buyerFormatFn = null, formatFiatFn = null, formatPknFn = null } = {}) {
  const amount = Math.round(Number(pkn) || 0);
  if (amount <= 0) return '—';
  const cur = String(currency || 'EUR').trim().toUpperCase();
  if (typeof buyerFormatFn === 'function') {
    const label = buyerFormatFn(amount);
    if (label && !(cur !== 'PKN' && /^\d+(?:\.\d+)?\s*PKN$/i.test(label.trim()))) {
      return label;
    }
  }
  if (cur !== 'PKN' && typeof formatFiatFn === 'function') {
    const fiat = formatFiatFn(amount, cur);
    const pknText = typeof formatPknFn === 'function' ? formatPknFn(amount) : '';
    if (fiat) return pknText ? `${fiat} (${pknText})` : fiat;
  }
  if (typeof formatPknFn === 'function') return formatPknFn(amount) || '—';
  return `${amount} PKN`;
}

/** Compact single-line money label (local currency first when not PKN). */
export function formatDeckShortMoney(pkn, { currency = 'EUR', formatFiatFn = null, formatPknFn = null } = {}) {
  const amount = Math.round(Number(pkn) || 0);
  if (amount <= 0) return '—';
  const cur = String(currency || 'EUR').trim().toUpperCase();
  if (cur !== 'PKN' && typeof formatFiatFn === 'function') {
    const fiat = formatFiatFn(amount, cur);
    if (fiat) return fiat;
  }
  if (typeof formatPknFn === 'function') return formatPknFn(amount) || '—';
  return `${amount} PKN`;
}

/** Split "12.50 EUR (2500 PKN)" into main amount and secondary PKN text. */
export function splitMoneyParts(label) {
  const text = String(label || '—');
  const match = text.match(/^(.*?)\s*\(([^()]+)\)$/);
  if (match) return { main: match[1].trim(), sub: match[2].trim() };
  return { main: text, sub: '' };
}

/** Count playable cards in a deck (excluding bench). */
export function countDeckCards(deck) {
  let total = 0;
  for (const item of Array.isArray(deck?.items) ? deck.items : []) {
    const sec = String(item?.section || 'main').toLowerCase();
    if (EXCLUDED_COUNT_SECTIONS.has(sec)) continue;
    total += Math.max(0, Math.trunc(Number(item?.qty) || 0));
  }
  return total;
}

/** Count total qty across all sections for a given card key. */
export function deckQtyForKey(deck, key, { includeBench = false } = {}) {
  let total = 0;
  for (const item of Array.isArray(deck?.items) ? deck.items : []) {
    if (item?.key !== key) continue;
    const sec = String(item?.section || 'main').toLowerCase();
    if (!includeBench && EXCLUDED_COUNT_SECTIONS.has(sec)) continue;
    total += Math.max(0, Math.trunc(Number(item?.qty) || 0));
  }
  return total;
}

/** Group deck items by section key. */
export function groupDeckItems(deck) {
  const map = new Map();
  for (const item of Array.isArray(deck?.items) ? deck.items : []) {
    const qty = Math.max(0, Math.trunc(Number(item?.qty) || 0));
    if (!qty) continue;
    const sec = String(item?.section || 'main').toLowerCase();
    if (!map.has(sec)) map.set(sec, []);
    map.get(sec).push(item);
  }
  return map;
}

/** Total copies in a deck section. */
export function sectionCount(deck, sectionKey) {
  const target = String(sectionKey || '').toLowerCase();
  let total = 0;
  for (const item of Array.isArray(deck?.items) ? deck.items : []) {
    if (String(item?.section || 'main').toLowerCase() !== target) continue;
    total += Math.max(0, Math.trunc(Number(item?.qty) || 0));
  }
  return total;
}

/** Compute the target summary denominator for a format (e.g. "42/50" or "60"). */
export function primarySectionProgress(deck, format) {
  const sections = Array.isArray(format?.sections) ? format.sections : [];
  const main = sections.find((s) => s.key === 'main')
    || sections.find((s) => s.key === 'spellbook')
    || sections[0];
  if (!main) return { count: countDeckCards(deck), target: 0, label: String(countDeckCards(deck)) };
  const count = sectionCount(deck, main.key);
  const target = main.max && main.max === main.min ? main.max : (main.min || 0);
  return {
    count,
    target,
    label: target > 0 ? `${count}/${target}` : String(count),
  };
}

/** Rule badge tone from checkDeck output. */
export function ruleStateOf(issues = []) {
  const list = Array.isArray(issues) ? issues : [];
  if (list.some((i) => i.level === 'error')) return 'error';
  if (list.some((i) => i.level === 'note')) return 'note';
  return 'ok';
}

/** Up to 3 card image URLs for a deck tile's fanned preview: leaders/heroes/legends first, then most-copied non-resource cards. */
export function deckFanImages(deck, index = null) {
  const items = (Array.isArray(deck?.items) ? deck.items : [])
    .filter((i) => String(i?.section || 'main').toLowerCase() !== 'bench');
  const ranked = items.map((item) => {
    const card = index?.byKey?.get(item.key) || (index?.byCardId?.get(String(item.cardId)) || null);
    const sec = String(item.section || 'main').toLowerCase();
    const kind = String(card?.kind || item.kind || '').trim().toLowerCase();
    const isLead = FAN_LEAD_KINDS.has(sec) || FAN_LEAD_KINDS.has(kind);
    const isResource = FAN_LOW_KINDS.has(sec)
      || FAN_LOW_KINDS.has(kind)
      || kind.includes('energy')
      || kind.includes('basic land');
    const tier = isLead ? 0 : (isResource ? 2 : 1);
    return {
      tier,
      qty: Number(item.qty) || 0,
      url: deckCardImageUrl(card?.image || item?.image || ''),
    };
  }).sort((a, b) => a.tier - b.tier || b.qty - a.qty);

  const out = [];
  const seen = new Set();
  for (const row of ranked) {
    if (out.length >= 3) break;
    if (!row.url || seen.has(row.url)) continue;
    seen.add(row.url);
    out.push(row.url);
  }
  return out;
}

/** Add or update a card copy in a deck's items array immutably. */
export function addCardToItems(items, card, section, delta = 1) {
  const list = Array.isArray(items) ? items.map((i) => ({ ...i })) : [];
  const sec = String(section || 'main').toLowerCase();
  const key = card.key || card.cardId || card.name;
  const idx = list.findIndex((i) => i.key === key && String(i.section || 'main').toLowerCase() === sec);
  if (idx >= 0) {
    const nextQty = Math.min(99, Math.max(0, (Number(list[idx].qty) || 0) + delta));
    if (nextQty <= 0) list.splice(idx, 1);
    else list[idx].qty = nextQty;
    return list;
  }
  if (delta <= 0) return list;
  list.push({
    key,
    cardId: String(card.cardId || ''),
    name: String(card.name || key),
    number: String(card.number || ''),
    set: String(card.set || ''),
    image: card.image ? String(card.image) : undefined,
    section: sec,
    qty: Math.min(99, Math.max(1, delta)),
  });
  return list;
}

/** Remove `delta` copies of a card key from its section (or whichever section contains it). */
export function removeCardFromItems(items, key, preferredSection = '', delta = 1) {
  const list = Array.isArray(items) ? items.map((i) => ({ ...i })) : [];
  const pref = String(preferredSection || '').toLowerCase();
  let idx = pref ? list.findIndex((i) => i.key === key && String(i.section || 'main').toLowerCase() === pref) : -1;
  if (idx < 0) idx = list.findIndex((i) => i.key === key && String(i.section || 'main').toLowerCase() !== 'bench');
  if (idx < 0) return list;
  const nextQty = (Number(list[idx].qty) || 0) - delta;
  if (nextQty <= 0) list.splice(idx, 1);
  else list[idx].qty = nextQty;
  return list;
}

/** Move a line (all copies) from one section to another, merging if target line exists. */
export function moveItemSection(items, key, fromSection, toSection) {
  const from = String(fromSection || 'main').toLowerCase();
  const to = String(toSection || 'main').toLowerCase();
  if (from === to) return Array.isArray(items) ? items : [];
  const list = Array.isArray(items) ? items.map((i) => ({ ...i })) : [];
  const srcIdx = list.findIndex((i) => i.key === key && String(i.section || 'main').toLowerCase() === from);
  if (srcIdx < 0) return list;
  const [moved] = list.splice(srcIdx, 1);
  const dstIdx = list.findIndex((i) => i.key === key && String(i.section || 'main').toLowerCase() === to);
  if (dstIdx >= 0) {
    list[dstIdx].qty = Math.min(99, (Number(list[dstIdx].qty) || 0) + (Number(moved.qty) || 0));
  } else {
    moved.section = to;
    list.push(moved);
  }
  return list;
}

/** Swap the selected printing of a line item (keeps section and qty). */
export function setItemPrinting(items, key, section, printing) {
  const sec = String(section || 'main').toLowerCase();
  return (Array.isArray(items) ? items : []).map((item) => {
    if (item.key !== key || String(item.section || 'main').toLowerCase() !== sec) return item;
    const cardId = Array.isArray(printing) ? String(printing[0] || '') : String(printing?.cardId || item.cardId || '');
    const number = Array.isArray(printing) ? String(printing[1] || item.number || '') : String(printing?.number || item.number || '');
    const set = Array.isArray(printing) ? String(printing[2] || item.set || '') : String(printing?.set || item.set || '');
    const image = Array.isArray(printing) ? String(printing[3] || item.image || '') : String(printing?.image || item.image || '');
    return { ...item, cardId, number, set, image: image || item.image };
  });
}

/** Convert normalized competitive decklist sections into `deck-store` items. */
export function competitiveSectionsToDeckItems(sections, gameId = 'pokemon') {
  const items = [];
  for (const sec of Array.isArray(sections) ? sections : []) {
    const rawKey = String(sec?.key || 'main').toLowerCase();
    // Pokémon decks keep Pokémon/Trainer/Energy inside `main`.
    const targetSec = gameId === 'pokemon' && ['pokemon', 'trainer', 'energy'].includes(rawKey)
      ? 'main'
      : rawKey;
    for (const row of Array.isArray(sec?.cards) ? sec.cards : []) {
      const cardId = String(row?.marketplaceCardId || row?.cardId || '').trim();
      const setNum = [row?.set, row?.num].filter(Boolean).join('-').trim();
      const key = setNum || cardId || String(row?.name || 'card').trim();
      items.push({
        key,
        cardId,
        name: String(row?.name || key),
        number: String(row?.num || ''),
        set: String(row?.set || ''),
        image: row?.scanUrl || row?.imageUrl || undefined,
        section: targetSec,
        qty: Math.max(1, Math.min(99, Math.trunc(Number(row?.count) || 1))),
      });
    }
  }
  return items;
}

/** Calculate visible row range for a virtualized grid. */
export function virtualWindow({ totalItems, columns, rowHeight, scrollTop, viewportHeight, overscanRows = 2 }) {
  const cols = Math.max(1, Math.trunc(Number(columns) || 1));
  const total = Math.max(0, Math.trunc(Number(totalItems) || 0));
  const totalRows = Math.ceil(total / cols);
  const rh = Math.max(1, Number(rowHeight) || 220);
  const vh = Math.max(1, Number(viewportHeight) || 600);
  const st = Math.max(0, Number(scrollTop) || 0);
  const firstVisible = Math.floor(st / rh);
  const lastVisible = Math.ceil((st + vh) / rh);
  const startRow = Math.max(0, firstVisible - overscanRows);
  const endRow = Math.min(totalRows, lastVisible + overscanRows);
  return {
    totalRows,
    totalHeight: totalRows * rh,
    startRow,
    endRow,
    startIndex: startRow * cols,
    endIndex: Math.min(total, endRow * cols),
    offsetTop: startRow * rh,
  };
}

/** Next focused card index for desktop arrow-key grid navigation. */
export function moveGridIndex(current, key, columns, total) {
  if (total <= 0) return -1;
  const cols = Math.max(1, Math.trunc(Number(columns) || 1));
  const cur = current < 0 ? 0 : Math.min(total - 1, current);
  if (key === 'ArrowRight') return Math.min(total - 1, cur + 1);
  if (key === 'ArrowLeft') return Math.max(0, cur - 1);
  if (key === 'ArrowDown') return Math.min(total - 1, cur + cols);
  if (key === 'ArrowUp') return cur >= cols ? cur - cols : cur;
  return cur;
}

/** Convert owned card id sets (from owned-cards store) into a count map (1 copy minimum per id). */
export function ownedSetToCounts(ownedIds) {
  const out = new Map();
  if (!ownedIds) return out;
  for (const id of ownedIds) {
    const clean = String(id ?? '').trim();
    if (clean) out.set(clean, 1);
  }
  return out;
}

/**
 * Sum real owned copy counts across holdings and unlinked live listings.
 * Uses the passed `splitFn` (`splitOwnedDesk`) so linked listings are never double-counted with holdings.
 */
export function ownedCountsFromCollection(holdings = [], listings = [], splitFn = null) {
  const out = new Map();
  const desk = typeof splitFn === 'function'
    ? splitFn(holdings, listings)
    : { held: (holdings || []).map((holding) => ({ holding })), listed: (listings || []).map((listing) => ({ listing })) };
  const add = (row, qty) => {
    const n = Math.max(0, Math.trunc(Number(qty) || 0));
    if (!n || !row) return;
    const ids = new Set();
    const cardId = String(row.cardId ?? row.card_id ?? '').trim();
    const blueprintId = String(row.blueprintId ?? row.blueprint_id ?? '').trim();
    if (cardId) ids.add(cardId);
    if (blueprintId) ids.add(blueprintId);
    for (const id of ids) out.set(id, (out.get(id) || 0) + n);
  };
  for (const entry of desk.held) {
    add(entry.holding, entry.holding?.quantity);
  }
  for (const entry of desk.listed) {
    if (entry.holding) add(entry.holding, entry.holding?.quantity);
    else add(entry.listing, entry.listing?.quantityAvailable ?? entry.listing?.quantity_available);
  }
  return out;
}

/** Copy limit for a given card in a format, or null when unlimited. */
export function copyLimitForCard(card, format) {
  const copies = format?.copies;
  if (!copies) return null;
  if (copies.byRarity && card?.stats?.rarity) {
    const r = String(card.stats.rarity).trim().toLowerCase();
    if (copies.byRarity[r] !== undefined) return copies.byRarity[r];
  }
  return Number.isFinite(Number(copies.max)) ? Number(copies.max) : null;
}

/** Capitalize first letter for compact display labels. */
export function labelize(value) {
  const text = String(value || '').trim().replace(/_/g, ' ');
  if (!text) return '';
  return text[0].toUpperCase() + text.slice(1);
}

/** Human-readable save status label (short, no paragraphs). */
export function saveStatusLabel({ signedIn, status, storage, offline }) {
  if (storage === 'failed') return 'Storage full';
  if (!signedIn) return 'Kept on this device';
  if (offline || status === 'offline') return 'Offline';
  if (status === 'conflict') return 'Changed elsewhere';
  if (status === 'error') return 'Save failed';
  if (status === 'saving') return 'Saving…';
  if (status === 'saved') return 'Saved';
  return 'Auto-save';
}

/** Human-readable owned share string (e.g. "12/50 owned"). */
export function ownedShareLabel(owned) {
  if (!owned || !owned.needed) return '';
  const have = (Number(owned.exact) || 0) + (Number(owned.other) || 0);
  return `${have}/${owned.needed} owned`;
}
