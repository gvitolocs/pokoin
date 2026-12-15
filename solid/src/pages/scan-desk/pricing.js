/**
 * Batch pricing on the Scan desk: the batch defaults name a pricing group
 * (`pricingGroupId`) or a strategy (`pricingStrategyId`), at most one, and a
 * row can name its own. On submit, a row with no price is listed paused at 0;
 * the desk then prices the created listings once per choice with
 * `applyPricing` (docs/SCAN_CONNECT.md, "Batch pricing") — every row that
 * named it, except the ones whose price the seller typed. One line after the
 * calls says what was priced, what was kept and what got no price (docs/
 * PRICING.md, "Pricer").
 */

// Relative, not @market: node --test loads this module without Vite's alias.
import { localizeStrategyName, priceMarketName } from '../../../../market/src/pricer.js';

/**
 * A strategy name as the desk shows it: money in the seller's currency, never
 * PKN. Without a `ctx` (no caller passed one) the saved text stays as it is.
 */
const strategyLabel = (name, ctx) => (ctx ? localizeStrategyName(name, ctx) : String(name ?? ''));

/** The select value for the batch defaults: `group:<id>`, `strategy:<id>` or "". */
export function pricingChoiceValue(defaults) {
  const group = String(defaults?.pricingGroupId || '');
  if (group) return `group:${group}`;
  const strategy = String(defaults?.pricingStrategyId || '');
  return strategy ? `strategy:${strategy}` : '';
}

/** The defaults patch for a select value; always sends both keys. */
export function pricingChoicePatch(value) {
  const text = String(value || '');
  if (text.startsWith('group:')) return { pricingGroupId: text.slice(6), pricingStrategyId: '' };
  if (text.startsWith('strategy:')) return { pricingGroupId: '', pricingStrategyId: text.slice(9) };
  return { pricingGroupId: '', pricingStrategyId: '' };
}

/** Whether the batch defaults name a group or a strategy. */
export function batchHasPricing(defaults) {
  return pricingChoiceValue(defaults) !== '';
}

/**
 * Select options from `fetchPricingStrategies`: groups as "<name> · <strategy
 * name>", then strategies. A saved choice that is no longer in the list stays
 * selectable so the select shows what the batch holds. `ctx` is the seller's
 * currency context for the strategy names.
 */
export function pricingOptions(data, defaults, ctx = null) {
  const strategies = Array.isArray(data?.strategies) ? data.strategies : [];
  const groups = Array.isArray(data?.groups) ? data.groups : [];
  const strategyName = new Map(strategies.map((s) => [String(s.id), strategyLabel(s.name, ctx) || 'Strategy']));
  const groupOptions = groups.map((g) => ({
    value: `group:${g.id}`,
    label: `${g.name || 'Group'} · ${strategyName.get(String(g.strategyId)) || 'no strategy'}`,
  }));
  const strategyOptions = strategies.map((s) => ({ value: `strategy:${s.id}`, label: strategyLabel(s.name, ctx) || 'Strategy' }));
  const current = pricingChoiceValue(defaults);
  if (current.startsWith('group:') && !groupOptions.some((o) => o.value === current)) {
    groupOptions.push({ value: current, label: 'Group not found' });
  }
  if (current.startsWith('strategy:') && !strategyOptions.some((o) => o.value === current)) {
    strategyOptions.push({ value: current, label: 'Strategy not found' });
  }
  return { groups: groupOptions, strategies: strategyOptions };
}

/** The line under the select. */
export function pricingHint(defaults) {
  const value = pricingChoiceValue(defaults);
  if (!value) return '';
  const base = "Unpriced cards get the strategy's price when the batch loads and go on sale. Cards with no market price stay paused";
  return value.startsWith('group:') ? `${base} in the group.` : `${base}.`;
}

/**
 * A row's own pricing choice, as the server keeps it (`clean_row_pricing`):
 * `{ groupId }`, `{ strategyId }`, `{ none: true }` (stay unpriced), or null
 * (the batch's).
 */
export function rowOwnPricing(row) {
  const raw = row?.pricing;
  if (!raw || typeof raw !== 'object') return raw === 'none' ? { none: true } : null;
  if (raw.none === true) return { none: true };
  const group = String(raw.groupId || '').trim();
  if (group) return { groupId: group };
  const strategy = String(raw.strategyId || '').trim();
  return strategy ? { strategyId: strategy } : null;
}

/** What prices a row at submit (`row_pricing`): its own choice, else the batch's; null for none. */
export function effectiveRowPricing(row, defaults) {
  const own = rowOwnPricing(row);
  if (own?.none) return null;
  if (own) return own;
  const value = pricingChoiceValue(defaults);
  if (value.startsWith('group:')) return { groupId: value.slice(6) };
  if (value.startsWith('strategy:')) return { strategyId: value.slice(9) };
  return null;
}

/** An unpriced row is priced at submit (no "Needs a price"). */
export function rowIsPriced(row, defaults) {
  return effectiveRowPricing(row, defaults) != null;
}

/**
 * The row's pricing chip: `{ label, kind }` with kind 'own' (the row's own
 * choice, highlighted), 'batch' (the batch default, greyed) or 'none'.
 * `ctx` is the seller's currency context for a strategy name.
 */
export function rowPricingChip(row, defaults, data, ctx = null) {
  const own = rowOwnPricing(row);
  if (own?.none) return { label: 'None', kind: 'none' };
  const choice = own || effectiveRowPricing(row, defaults);
  const kind = own ? 'own' : 'batch';
  if (!choice) return { label: 'Suggested', kind };
  const strategies = Array.isArray(data?.strategies) ? data.strategies : [];
  const groups = Array.isArray(data?.groups) ? data.groups : [];
  const name = choice.groupId
    ? groups.find((g) => String(g.id) === choice.groupId)?.name || 'Group not found'
    : strategyLabel(strategies.find((s) => String(s.id) === choice.strategyId)?.name, ctx) || 'Strategy not found';
  return { label: name, kind };
}

/**
 * The item patch for a choice in the pricer pop-up's row mode: `{ kind:
 * 'batch' }` → null (the batch's), 'none' → `{ none: true }`, 'group' /
 * 'strategy' with `id`.
 */
export function rowPricingPatch(choice) {
  if (choice?.kind === 'none') return { none: true };
  if (choice?.kind === 'group' && choice.id) return { groupId: String(choice.id) };
  if (choice?.kind === 'strategy' && choice.id) return { strategyId: String(choice.id) };
  return null;
}

/**
 * A row whose price the seller typed: it is theirs, and no strategy or group
 * run may write over it. A row with no price (or one still at 0), or with the
 * desk's own suggestion, is the pricing tool's business.
 */
export function keepsTypedRowPrice(row) {
  const price = Number(row?.pricePkn);
  return Number.isFinite(price) && price > 0 && row?.priceSuggested === false;
}

/** The desk rows by item id, so a submit answer can find the row it priced. */
function rowsByItem(rows) {
  const map = new Map();
  for (const row of rows || []) if (row?.id) map.set(String(row.id), row);
  return map;
}

/**
 * The `applyPricing` calls after a submit: one per group with every created
 * listing that joined it, one per strategy with the rows that named it. A row
 * is sent while its price is empty or the desk's suggestion; a price the
 * seller typed is kept (`keepsTypedRowPrice`) and never sent. `rows` are the
 * desk's rows, matched by `itemId`; an older answer without `rowPricing`
 * prices the batch's choice over every created listing.
 */
export function pricingApplyBodies(result, rows = []) {
  const entries = Array.isArray(result?.rowPricing) ? result.rowPricing : null;
  if (entries) {
    const byItem = rowsByItem(rows);
    const groups = new Map();
    const strategies = new Map();
    for (const entry of entries) {
      const listingId = entry?.listingId;
      if (!listingId) continue;
      if (keepsTypedRowPrice(byItem.get(String(entry?.itemId)))) continue;
      if (entry.groupId) {
        groups.set(entry.groupId, [...(groups.get(entry.groupId) || []), listingId]);
      } else if (entry.strategyId) {
        strategies.set(entry.strategyId, [...(strategies.get(entry.strategyId) || []), listingId]);
      }
    }
    return [
      ...[...groups].map(([groupId, listingIds]) => ({ groupId, listingIds })),
      ...[...strategies].map(([strategyId, listingIds]) => ({ strategyId, listingIds })),
    ];
  }
  const pricing = result?.pricing;
  if (!pricing || (!pricing.groupId && !pricing.strategyId)) return [];
  const listingIds = (Array.isArray(result?.created) ? result.created : [])
    .map((entry) => entry?.listingId)
    .filter(Boolean);
  if (!listingIds.length) return [];
  return [pricing.groupId ? { groupId: pricing.groupId, listingIds } : { strategyId: pricing.strategyId, listingIds }];
}

/** Whether the submit priced anything: the batch or a row named a choice. */
export function batchPricingWasAsked(result) {
  const entries = Array.isArray(result?.rowPricing) ? result.rowPricing : null;
  if (entries) return entries.some((entry) => entry?.groupId || entry?.strategyId);
  const pricing = result?.pricing;
  return Boolean(pricing?.groupId || pricing?.strategyId);
}

/** The choices the submit's rows named, in the order the rows name them. */
function pricingChoices(result) {
  const seen = [];
  const remember = (choice) => {
    if (choice && !seen.some((one) => one.groupId === choice.groupId && one.strategyId === choice.strategyId)) seen.push(choice);
  };
  for (const entry of Array.isArray(result?.rowPricing) ? result.rowPricing : []) {
    remember(entry?.groupId ? { groupId: String(entry.groupId) } : entry?.strategyId ? { strategyId: String(entry.strategyId) } : null);
  }
  const pricing = result?.pricing;
  remember(pricing?.groupId ? { groupId: String(pricing.groupId) } : pricing?.strategyId ? { strategyId: String(pricing.strategyId) } : null);
  return seen;
}

/** The names and price sources of those choices, as the strategies answer states them. */
function pricingChoiceInfo(choices, data, ctx) {
  const strategies = Array.isArray(data?.strategies) ? data.strategies : [];
  const groups = Array.isArray(data?.groups) ? data.groups : [];
  return choices.map((choice) => {
    if (choice.groupId) {
      const group = groups.find((entry) => String(entry.id) === choice.groupId);
      const strategy = strategies.find((entry) => String(entry.id) === String(group?.strategyId));
      return { name: group?.name || 'Group not found', source: strategy?.source };
    }
    const strategy = strategies.find((entry) => String(entry.id) === choice.strategyId);
    return { name: strategyLabel(strategy?.name, ctx) || 'Strategy not found', source: strategy?.source };
  });
}

/** The one line the desk shows after its post-submit `applyPricing` calls. */
export function pricingSummaryLine(result, rows, answers, data, ctx = null) {
  const byItem = rowsByItem(rows);
  const kept = (Array.isArray(result?.rowPricing) ? result.rowPricing : [])
    .filter((entry) => keepsTypedRowPrice(byItem.get(String(entry?.itemId)))).length;
  const sum = sumPricingAnswers(answers);
  const info = pricingChoiceInfo(pricingChoices(result), data, ctx);
  const names = info.map((entry) => entry.name);
  const sources = [...new Set(info.map((entry) => priceMarketName(entry.source)).filter(Boolean))];
  const none = sum.noComp;
  return `Priced ${plural(sum.applied, 'card', 'cards')} with ${names.join(' and ') || 'the batch pricing'}; `
    + `${kept} kept your typed price; ${none} ${none === 1 ? 'has' : 'have'} no ${sources.join(' and ') || 'market'} price yet`;
}

/**
 * Why a strategy or group left one card without a price, as the seller reads
 * it: the apply answer's own reason, else what the comp says about the source.
 * '' when the row got a price or nothing explains it.
 */
export function noPriceReason(explained) {
  if (!explained) return '';
  if (explained.finalPkn != null) return '';
  if (explained.reason) return String(explained.reason);
  const label = priceMarketName(explained.source);
  if (!label) return '';
  if (explained.sourceStatus === 'unavailable') return `${label} data is not available right now`;
  if (explained.sourceStatus === 'unconfigured') return `${label} is not set up`;
  if (explained.sourceStatus === 'empty' || explained.sourceStatus === 'available') return `${label} has no price for this card`;
  return '';
}

/**
 * Per-row notes after the post-submit apply calls: `{ [itemId]: why no price }`
 * for every row the tool was asked about and did not price. `answers` are the
 * `applyPricing` answers, whose `explain` is keyed by listing id.
 */
export function pricingRowReasons(result, rows, answers) {
  const byItem = rowsByItem(rows);
  const explained = new Map();
  for (const out of answers || []) {
    for (const [listingId, said] of Object.entries(out?.explain || {})) explained.set(String(listingId), said);
  }
  const notes = {};
  for (const entry of Array.isArray(result?.rowPricing) ? result.rowPricing : []) {
    const listingId = String(entry?.listingId || '');
    if (!listingId || !explained.has(listingId)) continue;
    const reason = noPriceReason(explained.get(listingId));
    const itemId = String(entry?.itemId || '');
    if (reason && itemId && byItem.has(itemId)) notes[itemId] = reason;
  }
  return notes;
}

/** The answers of several `applyPricing` calls as one. */
export function sumPricingAnswers(answers) {
  const sum = { applied: 0, activated: 0, noComp: 0, failed: [] };
  for (const out of answers || []) {
    sum.applied += Number(out?.applied) || 0;
    sum.activated += Number(out?.activated) || 0;
    sum.noComp += Number(out?.noComp) || 0;
    if (Array.isArray(out?.failed)) sum.failed.push(...out.failed);
  }
  return sum;
}

const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;

/** The line when `applyPricing` failed for some calls: the submit stands. */
export function pricingFailedLine(bodies) {
  const list = Array.isArray(bodies) ? bodies : [bodies];
  const inGroup = list.some((body) => body?.groupId);
  const where = inGroup ? 'Cards in a group stay there' : 'Unpriced cards are paused';
  return `Pricing failed for ${plural(list.length, 'choice', 'choices')}. ${where} and can be priced from the Pricer tab.`;
}
