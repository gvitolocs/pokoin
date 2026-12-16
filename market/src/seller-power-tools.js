import { parseListingLocation, rowLocationText } from './inventory-listings.js';

// ============================================================================
// 1. Shared Job Ledger & Seller Persistence
// ============================================================================

const JOBS_STORE_ID = 'pokoin.sellerJobs.v1';
const FLOORS_STORE_ID = 'pokoin.rarityFloors.v1';
const EXPENSES_STORE_ID = 'pokoin.sellerExpenses.v1';
const PICKED_STAGE_STORE_ID = 'pokoin.fulfilmentState.v1';
const MAX_JOBS = 120;

export function readStorageJson(key, fallback) {
  try {
    const raw = globalThis.localStorage?.getItem(key);
    return raw ? JSON.parse(raw) : fallback;
  } catch (_) {
    return fallback;
  }
}

export function writeStorageJson(key, value) {
  try {
    globalThis.localStorage?.setItem(key, JSON.stringify(value));
  } catch (_) { /* private mode / quota */ }
}

/** Record a completed or failed Seller Desk operation in the Sync & Jobs ledger. */
export function recordSellerJob(entry) {
  const list = readSellerJobs();
  const next = {
    id: entry.id || `job-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
    kind: entry.kind || 'bulk', // 'quantity' | 'price' | 'reservation' | 'bulk' | 'sync'
    title: String(entry.title || 'Seller operation'),
    channel: String(entry.channel || 'Pokoin'),
    status: entry.status || (Number(entry.failed) > 0 && !Number(entry.succeeded) ? 'failed' : (Number(entry.failed) > 0 ? 'partial' : 'ok')),
    total: Math.max(0, Number(entry.total) || 0),
    succeeded: Math.max(0, Number(entry.succeeded) || 0),
    failed: Math.max(0, Number(entry.failed) || 0),
    durationMs: Math.max(0, Math.round(Number(entry.durationMs) || 0)),
    createdAt: entry.createdAt || new Date().toISOString(),
    summary: String(entry.summary || ''),
    errors: Array.isArray(entry.errors) ? entry.errors.slice(0, 25).map(String) : [],
  };
  const merged = [next, ...list.filter((item) => item.id !== next.id)].slice(0, MAX_JOBS);
  writeStorageJson(JOBS_STORE_ID, merged);
  return next;
}

export function readSellerJobs() {
  const raw = readStorageJson(JOBS_STORE_ID, []);
  return Array.isArray(raw) ? raw : [];
}

export function clearSellerJobs() {
  writeStorageJson(JOBS_STORE_ID, []);
}

// ============================================================================
// 2. Rarity Floors & Guardrails
// ============================================================================

export const RARITY_TIERS = [
  { id: 'common', label: 'Common', defaultMinPkn: 2, color: '#9ca3af' },
  { id: 'uncommon', label: 'Uncommon', defaultMinPkn: 4, color: '#cbd5e1' },
  { id: 'rare', label: 'Rare', defaultMinPkn: 10, color: '#60a5fa' },
  { id: 'holo', label: 'Holo Rare', defaultMinPkn: 20, color: '#38bdf8' },
  { id: 'double_rare', label: 'Double Rare / EX / V', defaultMinPkn: 35, color: '#a78bfa' },
  { id: 'ultra_rare', label: 'Ultra Rare / Full Art', defaultMinPkn: 90, color: '#c084fc' },
  { id: 'illustration_rare', label: 'Illustration / Alt Art', defaultMinPkn: 140, color: '#f472b6' },
  { id: 'secret_rare', label: 'Secret / Hyper / Gold', defaultMinPkn: 250, color: '#fbbf24' },
  { id: 'promo', label: 'Promo / Special', defaultMinPkn: 25, color: '#34d399' },
];

export function defaultRarityFloorConfig() {
  const floors = {};
  for (const tier of RARITY_TIERS) floors[tier.id] = tier.defaultMinPkn;
  return {
    floors,
    foilMultiplier: 1.25,
    firstEdMultiplier: 1.5,
    maxDropPct: 25,
    action: 'clamp', // 'clamp' | 'pause'
    minFloorGlobalPkn: 1,
    profiles: [
      { id: 'balanced', name: 'Balanced EU Market', source: 'cardtrader', basis: 'offers', minSellerRating: 98, excludeOutliers: true },
      { id: 'zero-fast', name: 'CardTrader Zero Fast Turn', source: 'cardtrader', basis: 'zero', minSellerRating: 99, excludeOutliers: true },
      { id: 'cm-pro', name: 'Cardmarket Pro Floor', source: 'cardmarketpro', basis: 'offers', minSellerRating: 97, excludeOutliers: false },
    ],
    activeProfileId: 'balanced',
  };
}

export function readRarityFloorConfig() {
  const base = defaultRarityFloorConfig();
  const saved = readStorageJson(FLOORS_STORE_ID, null);
  if (!saved || typeof saved !== 'object') return base;
  return {
    ...base,
    ...saved,
    floors: { ...base.floors, ...(saved.floors || {}) },
    profiles: Array.isArray(saved.profiles) && saved.profiles.length ? saved.profiles : base.profiles,
  };
}

export function saveRarityFloorConfig(cfg) {
  writeStorageJson(FLOORS_STORE_ID, cfg);
}

/** Classify a card or listing row into one of the canonical RARITY_TIERS ids. */
export function classifyCardRarity(row) {
  const raw = `${row?.rarity || ''} ${row?.rarityName || ''} ${row?.rarity_name || ''} ${row?.subtypes || ''}`.toLowerCase();
  const name = String(row?.cardName || row?.name || '').toLowerCase();
  const set = String(row?.setName || row?.set_name || '').toLowerCase();

  if (/\b(secret|hyper|gold|rainbow|shining|shiny\s+rare|ace\s+spec|mythic)\b/.test(raw)) return 'secret_rare';
  if (/\b(special\s+illustration|illustration\s+rare|alt(?:ernate)?\s+art|trainer\s+gallery|galarian\s+gallery|sir|ir)\b/.test(raw)) return 'illustration_rare';
  if (/\b(ultra\s+rare|full\s+art|vmax|vstar|gx\s+full|ur)\b/.test(raw)) return 'ultra_rare';
  if (/\b(double\s+rare|rr\b|ex\b|gx\b|\bv\b)/.test(raw)) return 'double_rare';
  if (/\bpromo\b/.test(raw) || /\bpromo\b/.test(set)) return 'promo';
  if (/\b(holo|foil|super\s+rare)\b/.test(raw)) return 'holo';
  if (/\buncommon\b/.test(raw)) return 'uncommon';
  if (/\bcommon\b/.test(raw)) return 'common';
  if (/\brare\b/.test(raw)) return 'rare';

  // Fallback heuristics from card name when rarity field is omitted on listing rows
  if (/\b(vmax|vstar|gx|lv\.x|prime|legend)\b/.test(name)) return 'ultra_rare';
  if (/\b(ex|v)\b/.test(name)) return 'double_rare';
  if (row?.reverse === true || row?.foilState === 'holo') return 'holo';
  return 'rare';
}

/** Compute the effective minimum floor (in PKN) for one listing row under config. */
export function effectiveRarityFloorPkn(row, config) {
  const cfg = config || defaultRarityFloorConfig();
  const tierId = classifyCardRarity(row);
  let floor = Math.max(
    Number(cfg.minFloorGlobalPkn) || 0,
    Number(cfg.floors?.[tierId]) || 0,
  );
  const isFoil = row?.reverse === true || row?.foilState === 'reverse' || row?.foilState === 'holo' || row?.foilState === 'foil';
  const isFirstEd = row?.firstEdition === true || row?.first_edition === true;
  if (isFoil && Number(cfg.foilMultiplier) > 1) floor *= Number(cfg.foilMultiplier);
  if (isFirstEd && Number(cfg.firstEdMultiplier) > 1) floor *= Number(cfg.firstEdMultiplier);
  return Math.max(1, Math.round(floor));
}

/** Audit live listings against configured rarity floors and guardrails. */
export function evaluateRarityFloors(rows, config) {
  const cfg = config || defaultRarityFloorConfig();
  const violations = [];
  let safeCount = 0;
  let totalReclaimPkn = 0;
  const byTier = new Map(RARITY_TIERS.map((t) => [t.id, { ...t, count: 0, violated: 0 }]));

  for (const row of (Array.isArray(rows) ? rows : [])) {
    if (String(row?.status || 'active').toLowerCase() === 'inactive') continue;
    const tierId = classifyCardRarity(row);
    const stat = byTier.get(tierId);
    if (stat) stat.count += 1;

    const currentPkn = Math.max(0, Number(row?.pricePkn ?? row?.price_pkn ?? 0) || 0);
    const floorPkn = effectiveRarityFloorPkn(row, cfg);
    const qty = Math.max(1, Number(row?.quantityAvailable ?? row?.quantity_available ?? 1) || 1);

    if (currentPkn > 0 && currentPkn < floorPkn) {
      if (stat) stat.violated += 1;
      const deltaPkn = floorPkn - currentPkn;
      totalReclaimPkn += deltaPkn * qty;
      violations.push({
        id: String(row.id ?? ''),
        row,
        tierId,
        tierLabel: stat?.label || tierId,
        currentPkn,
        floorPkn,
        deltaPkn,
        qty,
        action: cfg.action === 'pause' ? 'pause' : 'clamp',
      });
    } else {
      safeCount += 1;
    }
  }

  violations.sort((a, b) => (b.deltaPkn * b.qty) - (a.deltaPkn * a.qty));
  return {
    violations,
    safeCount,
    totalReclaimPkn,
    tiers: [...byTier.values()],
  };
}

// ============================================================================
// 3. Sequential Location Formatting & Bulk Edit Stock Planner
// ============================================================================

export function formatSequentialSlot(box, indexOffset, { stackSize = 1, startStack = 1, startPosition = 1 } = {}) {
  const cleanBox = String(box || '').trim();
  if (!cleanBox) return '';
  const size = Math.max(1, Math.trunc(Number(stackSize) || 1));
  const s0 = Math.max(1, Math.trunc(Number(startStack) || 1));
  const p0 = size > 1 ? Math.min(size, Math.max(1, Math.trunc(Number(startPosition) || 1))) : 1;
  if (size <= 1) {
    return `${cleanBox}·${s0 + indexOffset}`;
  }
  const abs = ((s0 - 1) * size) + (p0 - 1) + indexOffset;
  const stack = Math.floor(abs / size) + 1;
  const pos = (abs % size) + 1;
  return `${cleanBox}·${stack}·${pos}`;
}

/**
 * Compute exact per-listing PATCH payloads and before/after diffs for Bulk Edit Stock.
 */
export function planBulkStockEdits(rows, patch = {}) {
  const list = Array.isArray(rows) ? rows : [];
  const plans = [];
  let seqIndex = 0;

  for (const row of list) {
    const id = String(row?.id ?? '');
    if (!id) continue;
    const body = {};
    const changes = [];

    // Price
    const oldPrice = Math.max(0, Number(row?.pricePkn ?? row?.price_pkn ?? 0) || 0);
    let nextPrice = oldPrice;
    const pMode = patch.priceMode || 'keep';
    const pVal = Number(patch.priceValue);
    const minFloor = Math.max(1, Number(patch.priceFloorPkn) || 1);
    if (pMode === 'flat' && Number.isFinite(pVal) && pVal > 0) {
      nextPrice = Math.max(minFloor, Math.round(pVal));
    } else if (pMode === 'pct' && Number.isFinite(pVal) && oldPrice > 0) {
      nextPrice = Math.max(minFloor, Math.round(oldPrice * (1 + (pVal / 100))));
    } else if (pMode === 'delta' && Number.isFinite(pVal) && oldPrice > 0) {
      nextPrice = Math.max(minFloor, Math.round(oldPrice + pVal));
    }
    if (nextPrice !== oldPrice && nextPrice > 0) {
      body.pricePkn = nextPrice;
      changes.push(`Price ${oldPrice} → ${nextPrice} PKN`);
    }

    // Condition
    if (patch.condition && patch.condition !== 'keep') {
      const oldCond = String(row?.condition || 'NM').toUpperCase();
      const nextCond = String(patch.condition).toUpperCase();
      if (nextCond !== oldCond) {
        body.condition = nextCond;
        changes.push(`Cond ${oldCond} → ${nextCond}`);
      }
    }

    // Language
    if (patch.language && patch.language !== 'keep') {
      const oldLang = String(row?.language || 'EN').toUpperCase();
      const nextLang = String(patch.language).toUpperCase();
      if (nextLang !== oldLang) {
        body.language = nextLang;
        changes.push(`Lang ${oldLang} → ${nextLang}`);
      }
    }

    // Finish / Flags
    if (patch.reverse === true || patch.reverse === false) {
      if (Boolean(row?.reverse) !== patch.reverse) {
        body.reverse = patch.reverse;
        body.foilState = patch.reverse ? 'reverse' : 'standard';
        changes.push(patch.reverse ? '+Reverse' : '−Reverse');
      }
    }
    if (patch.firstEdition === true || patch.firstEdition === false) {
      if (Boolean(row?.firstEdition ?? row?.first_edition) !== patch.firstEdition) {
        body.firstEdition = patch.firstEdition;
        changes.push(patch.firstEdition ? '+1st Ed' : '−1st Ed');
      }
    }
    if (patch.signed === true || patch.signed === false) {
      if (Boolean(row?.signed) !== patch.signed) {
        body.signed = patch.signed;
        changes.push(patch.signed ? '+Signed' : '−Signed');
      }
    }
    if (patch.altered === true || patch.altered === false) {
      if (Boolean(row?.altered) !== patch.altered) {
        body.altered = patch.altered;
        changes.push(patch.altered ? '+Altered' : '−Altered');
      }
    }

    // Location
    const oldLoc = rowLocationText(row);
    if (patch.locationMode === 'clear' && oldLoc) {
      body.location = '';
      changes.push(`Loc "${oldLoc}" → (empty)`);
    } else if (patch.locationMode === 'set' && String(patch.locationBox || '').trim()) {
      const nextLoc = patch.sequentialSlots
        ? formatSequentialSlot(patch.locationBox, seqIndex, {
            stackSize: patch.stackSize,
            startStack: patch.startStack,
            startPosition: patch.startPosition,
          })
        : String(patch.locationBox).trim();
      seqIndex += 1;
      if (nextLoc !== oldLoc) {
        body.location = nextLoc;
        changes.push(`Loc → ${nextLoc}`);
      }
    }

    // Quantity
    const oldQty = Math.max(0, Number(row?.quantityAvailable ?? row?.quantity_available ?? 1) || 1);
    if (patch.qtyMode === 'set') {
      const q = Math.max(1, Math.trunc(Number(patch.qtyValue) || 1));
      if (q !== oldQty) {
        body.quantityAvailable = q;
        changes.push(`Qty ${oldQty} → ${q}`);
      }
    } else if (patch.qtyMode === 'delta') {
      const dq = Math.trunc(Number(patch.qtyValue) || 0);
      const q = Math.max(1, oldQty + dq);
      if (q !== oldQty) {
        body.quantityAvailable = q;
        changes.push(`Qty ${oldQty} → ${q}`);
      }
    }

    // Comment
    if (patch.commentMode === 'set') {
      const nextComment = String(patch.commentText || '').trim();
      const oldComment = String(row?.comment || '').trim();
      if (nextComment !== oldComment) {
        body.comment = nextComment;
        changes.push(nextComment ? `Note "${nextComment.slice(0, 22)}"` : 'Clear note');
      }
    }

    // Status
    if (patch.status && patch.status !== 'keep') {
      const oldStatus = String(row?.status || 'active').toLowerCase();
      if (patch.status !== oldStatus) {
        body.status = patch.status;
        changes.push(`Status ${oldStatus} → ${patch.status}`);
      }
    }

    if (changes.length > 0) {
      plans.push({ id, row, body, changes, oldPrice, nextPrice });
    }
  }

  return plans;
}

// ============================================================================
// 4. By-Expansion Bulk Intake Planner
// ============================================================================

export function buildExpansionBatchRows(cards, quantities, defaults = {}, existingByCardId = new Map()) {
  const list = Array.isArray(cards) ? cards : [];
  const qtyMap = quantities || {};
  const out = [];
  let seq = 0;

  for (const card of list) {
    const cardId = String(card?.id ?? card?.cardId ?? '');
    if (!cardId) continue;
    const qty = Math.max(0, Math.trunc(Number(qtyMap[cardId]) || 0));
    if (qty <= 0) continue;

    const marketPkn = Math.max(0, Math.round(Number(card?.marketPkn ?? card?.pricePkn ?? card?.cheapestPricePkn ?? 0) || 0));
    const floorPkn = Math.max(1, Math.round(Number(defaults.floorPkn) || 1));
    let pricePkn = floorPkn;
    if (defaults.priceMode === 'flat' && Number(defaults.flatPricePkn) > 0) {
      pricePkn = Math.max(floorPkn, Math.round(Number(defaults.flatPricePkn)));
    } else {
      const pct = Number(defaults.pctAdjust) || 0;
      const base = marketPkn > 0 ? marketPkn : Math.max(floorPkn, Math.round(Number(defaults.fallbackPricePkn) || 5));
      pricePkn = Math.max(floorPkn, Math.round(base * (1 + pct / 100)));
    }

    const box = String(defaults.location || '').trim();
    const location = box
      ? (defaults.sequentialSlots
          ? formatSequentialSlot(box, seq, {
              stackSize: defaults.stackSize,
              startStack: defaults.startStack,
              startPosition: defaults.startPosition,
            })
          : box)
      : '';
    seq += 1;

    out.push({
      cardId,
      card,
      qty,
      pricePkn,
      condition: defaults.condition || 'NM',
      language: defaults.language || 'EN',
      reverse: defaults.foil === 'reverse',
      foilState: defaults.foil || 'standard',
      firstEdition: Boolean(defaults.firstEdition),
      location,
      inStockCount: Number(existingByCardId.get(cardId)) || 0,
    });
  }

  const totalCards = out.reduce((sum, item) => sum + item.qty, 0);
  const totalPkn = out.reduce((sum, item) => sum + (item.qty * item.pricePkn), 0);
  return { rows: out, totalCards, totalPkn };
}

// ============================================================================
// 5. Fulfilment Pipeline & Location-Sorted Wave Picking
// ============================================================================

export function readFulfilmentState() {
  return readStorageJson(PICKED_STAGE_STORE_ID, { pickedKeys: {}, packedOrders: {} });
}

export function saveFulfilmentState(state) {
  writeStorageJson(PICKED_STAGE_STORE_ID, state);
}

/** Classify a sale row into 4 fulfilment pipeline stages (+ cancelled). */
export function classifyOrderStage(sale, packedOrders = {}) {
  const status = String(sale?.status || sale?.fulfillmentStatus || sale?.state || '').toLowerCase();
  if (/(cancel|refund|void|fail|expired)/.test(status)) return 'cancelled';
  if (/(deliver|complet|done|receiv)/.test(status)) return 'completed';
  if (/(ship|transit|sent|dispatch)/.test(status) || sale?.shippedAt || sale?.trackingCode) return 'shipped';
  const id = String(sale?.id || sale?.orderId || '');
  if (id && packedOrders[id]) return 'packed';
  return 'to_pick';
}

export function buildFulfilmentPipeline(sales, packedOrders = {}) {
  const buckets = { to_pick: [], packed: [], shipped: [], completed: [], cancelled: [] };
  for (const sale of (Array.isArray(sales) ? sales : [])) {
    const stage = classifyOrderStage(sale, packedOrders);
    buckets[stage].push({ ...sale, _stage: stage });
  }
  return buckets;
}

/**
 * Flatten items across orders, enrich with storage location, and sort by
 * Box -> Stack -> Position -> Card Name for fast physical shelf picking.
 */
export function buildPickingWave(orders, inventoryByCardId = new Map()) {
  const items = [];
  for (const order of (Array.isArray(orders) ? orders : [])) {
    const orderId = String(order?.id || order?.orderId || '');
    const buyer = order?.buyerName || order?.buyerUsername || order?.buyer || 'Buyer';
    const lines = Array.isArray(order?.items) && order.items.length
      ? order.items
      : [{
          cardId: order?.cardId,
          cardName: order?.cardName || order?.title || 'Card',
          setName: order?.setName || '',
          collectorNumber: order?.collectorNumber || '',
          condition: order?.condition || 'NM',
          language: order?.language || 'EN',
          quantity: order?.quantity || 1,
          location: order?.location || '',
          imageUrl: order?.imageUrl || order?.cardImageUrl || '',
        }];

    lines.forEach((line, idx) => {
      const cardId = String(line?.cardId || line?.card_id || '');
      const invMatch = cardId ? inventoryByCardId.get(cardId) : null;
      const location = String(line?.location || invMatch?.location || '').trim();
      const parsed = parseListingLocation(location);
      items.push({
        pickKey: `${orderId}:${cardId || idx}:${idx}`,
        orderId,
        buyer,
        cardId,
        cardName: line?.cardName || line?.name || 'Card',
        setName: line?.setName || line?.set_name || '',
        collectorNumber: line?.collectorNumber || line?.collector_number || '',
        condition: line?.condition || 'NM',
        language: line?.language || 'EN',
        quantity: Math.max(1, Number(line?.quantity ?? line?.qty ?? 1) || 1),
        imageUrl: line?.imageUrl || line?.cardImageUrl || invMatch?.cardImageUrl || '',
        location,
        box: parsed.box || 'zzz-unlocated',
        boxLabel: parsed.box || 'No location',
        stack: parsed.stack ?? 999999,
        position: parsed.position ?? 999999,
      });
    });
  }

  return items.sort((a, b) =>
    a.box.localeCompare(b.box)
    || a.stack - b.stack
    || a.position - b.position
    || a.cardName.localeCompare(b.cardName));
}

// ============================================================================
// 6. Cancelled Orders & Paused Listings Relist Queue
// ============================================================================

export function extractRecoverableItems(sales, listings) {
  const activeByCardId = new Map();
  const pausedListings = [];

  for (const row of (Array.isArray(listings) ? listings : [])) {
    const status = String(row?.status || 'active').toLowerCase();
    const cardId = String(row?.cardId || row?.card_id || '');
    if (status === 'active' && cardId) {
      activeByCardId.set(cardId, (activeByCardId.get(cardId) || 0) + (Number(row?.quantityAvailable ?? 1) || 1));
    } else if (status === 'paused') {
      pausedListings.push({
        key: `paused:${row.id}`,
        sourceKind: 'paused',
        listingId: String(row.id),
        cardId,
        cardName: row?.cardName || row?.name || 'Listing',
        setName: row?.setName || row?.set_name || '',
        collectorNumber: row?.collectorNumber || row?.collector_number || '',
        imageUrl: row?.cardImageUrl || row?.card_image_url || '',
        condition: row?.condition || 'NM',
        language: row?.language || 'EN',
        reverse: row?.reverse === true,
        firstEdition: Boolean(row?.firstEdition ?? row?.first_edition),
        location: rowLocationText(row),
        quantity: Math.max(1, Number(row?.quantityAvailable ?? 1) || 1),
        originalPricePkn: Math.max(1, Number(row?.pricePkn ?? row?.price_pkn ?? 1) || 1),
        date: String(row?.updatedAt || row?.createdAt || '').slice(0, 10),
        reason: 'Paused listing',
        alreadyInStock: 0,
      });
    }
  }

  const cancelledItems = [];
  for (const sale of (Array.isArray(sales) ? sales : [])) {
    const st = String(sale?.status || sale?.fulfillmentStatus || sale?.state || '').toLowerCase();
    if (!/(cancel|refund|void|expired)/.test(st)) continue;
    const orderId = String(sale?.id || sale?.orderId || '');
    const date = String(sale?.createdAt || sale?.soldAt || sale?.date || '').slice(0, 10);
    const lines = Array.isArray(sale?.items) && sale.items.length
      ? sale.items
      : [{
          cardId: sale?.cardId,
          cardName: sale?.cardName || sale?.title || 'Cancelled item',
          setName: sale?.setName || '',
          collectorNumber: sale?.collectorNumber || '',
          condition: sale?.condition || 'NM',
          language: sale?.language || 'EN',
          quantity: sale?.quantity || 1,
          pricePkn: sale?.pricePkn || sale?.totalPkn || 10,
          location: sale?.location || '',
          imageUrl: sale?.imageUrl || '',
        }];
    lines.forEach((line, idx) => {
      const cardId = String(line?.cardId || line?.card_id || '');
      cancelledItems.push({
        key: `cancelled:${orderId}:${cardId || idx}:${idx}`,
        sourceKind: 'cancelled',
        orderId,
        cardId,
        cardName: line?.cardName || line?.name || 'Cancelled item',
        setName: line?.setName || '',
        collectorNumber: line?.collectorNumber || '',
        imageUrl: line?.imageUrl || line?.cardImageUrl || '',
        condition: line?.condition || 'NM',
        language: line?.language || 'EN',
        reverse: line?.reverse === true,
        firstEdition: Boolean(line?.firstEdition),
        location: String(line?.location || '').trim(),
        quantity: Math.max(1, Number(line?.quantity ?? 1) || 1),
        originalPricePkn: Math.max(1, Math.round(Number(line?.pricePkn ?? line?.unitPricePkn ?? sale?.totalPkn ?? 10) || 10)),
        date,
        reason: `Order ${orderId.slice(0, 8) || 'cancelled'} (${st})`,
        alreadyInStock: cardId ? (activeByCardId.get(cardId) || 0) : 0,
      });
    });
  }

  return {
    cancelled: cancelledItems,
    paused: pausedListings,
    all: [...cancelledItems, ...pausedListings],
  };
}

// ============================================================================
// 7. Purchases & Tax Ledger + VAT / Margin Scheme Calculator + CSV Export
// ============================================================================

export function readSellerExpenses() {
  const raw = readStorageJson(EXPENSES_STORE_ID, []);
  return Array.isArray(raw) ? raw : [];
}

export function saveSellerExpenses(list) {
  writeStorageJson(EXPENSES_STORE_ID, Array.isArray(list) ? list : []);
}

function yearOf(dateStr) {
  const m = String(dateStr || '').match(/^(\d{4})/);
  return m ? m[1] : '';
}

function monthOf(dateStr) {
  const m = String(dateStr || '').match(/^(\d{4}-\d{2})/);
  return m ? m[1] : '';
}

/** Extract EUR/local-normalized monetary amount from a Pokoin sale or bought order row. */
function orderAmountEur(row, pknToEurRate = 0.005) {
  const cur = String(row?.currency || '').toUpperCase();
  const explicitEur = Number(row?.totalEur ?? row?.amountEur ?? row?.netEur ?? row?.grossEur);
  if (Number.isFinite(explicitEur) && explicitEur > 0) return explicitEur;
  const total = Number(row?.total ?? row?.amount ?? row?.subtotal);
  if (Number.isFinite(total) && total > 0 && (cur === 'EUR' || cur === 'USD')) {
    return cur === 'USD' ? total * 0.92 : total;
  }
  const pkn = Number(row?.totalPkn ?? row?.amountPkn ?? row?.pricePkn ?? 0);
  if (Number.isFinite(pkn) && pkn > 0) return pkn * pknToEurRate;
  return 0;
}

/**
 * Compute full seller tax & P&L ledger supporting Standard VAT and EU Margin Scheme.
 */
export function computeTaxLedger({
  sales = [],
  bought = [],
  expenses = [],
  year = 'all',
  scheme = 'margin', // 'margin' | 'standard'
  vatRatePct = 25,
  pknToEurRate = 0.005,
} = {}) {
  const matchYear = (dateStr) => year === 'all' || !year || yearOf(dateStr) === String(year);
  const monthly = new Map();
  const bumpMonth = (ym, field, val) => {
    if (!ym) return;
    const entry = monthly.get(ym) || { month: ym, revenue: 0, cogs: 0, fees: 0, net: 0 };
    entry[field] += val;
    entry.net = entry.revenue - entry.cogs - entry.fees;
    monthly.set(ym, entry);
  };

  let grossRevenue = 0;
  let refunds = 0;
  let feesAndShipping = 0;
  let salesCount = 0;
  const ledgerRows = [];

  for (const s of (Array.isArray(sales) ? sales : [])) {
    const date = String(s?.createdAt || s?.soldAt || s?.date || '').slice(0, 10);
    if (!matchYear(date)) continue;
    const st = String(s?.status || s?.state || '').toLowerCase();
    const amt = orderAmountEur(s, pknToEurRate);
    const fee = Number(s?.feeEur ?? s?.platformFeeEur ?? 0) || (amt * 0.05);
    const isCancelled = /(cancel|refund|void)/.test(st);
    if (isCancelled) {
      refunds += amt;
      ledgerRows.push({ date, type: 'Refund', ref: String(s?.id || ''), party: s?.buyerName || s?.channel || 'Buyer', category: 'Sales Refund', amount: -amt, fee: 0 });
      continue;
    }
    salesCount += 1;
    grossRevenue += amt;
    feesAndShipping += fee;
    bumpMonth(monthOf(date), 'revenue', amt);
    bumpMonth(monthOf(date), 'fees', fee);
    ledgerRows.push({
      date,
      type: 'Sale',
      ref: String(s?.id || ''),
      party: s?.buyerName || s?.source || 'Marketplace',
      category: s?.source || 'Pokoin Sale',
      amount: amt,
      fee,
    });
  }

  let boughtCogs = 0;
  for (const b of (Array.isArray(bought) ? bought : [])) {
    const date = String(b?.createdAt || b?.date || '').slice(0, 10);
    if (!matchYear(date)) continue;
    const st = String(b?.status || '').toLowerCase();
    if (/(cancel|refund|void)/.test(st)) continue;
    const amt = orderAmountEur(b, pknToEurRate);
    boughtCogs += amt;
    bumpMonth(monthOf(date), 'cogs', amt);
    ledgerRows.push({
      date,
      type: 'Purchase',
      ref: String(b?.id || ''),
      party: b?.sellerName || 'Pokoin Seller',
      category: 'Inventory Purchase',
      amount: -amt,
      fee: 0,
    });
  }

  let manualCogs = 0;
  let operatingExpenses = 0;
  for (const e of (Array.isArray(expenses) ? expenses : [])) {
    const date = String(e?.date || '').slice(0, 10);
    if (!matchYear(date)) continue;
    const amt = Math.max(0, Number(e?.amountEur) || 0);
    const isInventory = e?.category === 'inventory' || e?.category === 'collection' || e?.category === 'sealed';
    if (isInventory) manualCogs += amt;
    else operatingExpenses += amt;
    bumpMonth(monthOf(date), 'cogs', amt);
    ledgerRows.push({
      date,
      type: isInventory ? 'Purchase' : 'Expense',
      ref: String(e?.invoiceRef || e?.id || ''),
      party: e?.vendor || 'Supplier',
      category: e?.category || 'inventory',
      amount: -amt,
      fee: 0,
    });
  }

  const totalCogs = boughtCogs + manualCogs;
  const grossMargin = grossRevenue - totalCogs;
  const netProfitBeforeVat = grossRevenue - totalCogs - operatingExpenses - feesAndShipping;
  const rate = Math.max(0, Math.min(50, Number(vatRatePct) || 0)) / 100;
  // Margin Taxation Scheme: VAT applies only to positive margin (inclusive), not full turnover
  const taxableBase = scheme === 'margin' ? Math.max(0, grossMargin) : Math.max(0, grossRevenue);
  const estimatedVat = rate > 0 ? (taxableBase * rate) / (1 + rate) : 0;
  const netAfterVat = netProfitBeforeVat - estimatedVat;
  const marginPct = grossRevenue > 0 ? (netProfitBeforeVat / grossRevenue) * 100 : 0;

  ledgerRows.sort((a, b) => String(b.date).localeCompare(String(a.date)));
  const months = [...monthly.values()].sort((a, b) => a.month.localeCompare(b.month));

  return {
    salesCount,
    grossRevenue,
    refunds,
    boughtCogs,
    manualCogs,
    totalCogs,
    operatingExpenses,
    feesAndShipping,
    grossMargin,
    netProfitBeforeVat,
    taxableBase,
    estimatedVat,
    netAfterVat,
    marginPct,
    months,
    ledgerRows,
  };
}

function csvEscape(value) {
  const s = String(value ?? '');
  return /[",\r\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
}

export function ledgerToCsv(ledgerRows) {
  const header = ['Date', 'Type', 'Reference', 'Counterparty', 'Category', 'Amount_EUR', 'Fee_EUR'];
  const lines = [header.join(',')];
  for (const r of (Array.isArray(ledgerRows) ? ledgerRows : [])) {
    lines.push([
      r.date,
      r.type,
      r.ref,
      r.party,
      r.category,
      Number(r.amount || 0).toFixed(2),
      Number(r.fee || 0).toFixed(2),
    ].map(csvEscape).join(','));
  }
  return lines.join('\r\n');
}
