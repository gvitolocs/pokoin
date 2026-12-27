import { createMemo, createSignal, untrack } from 'solid-js';
import {
  applyPricing,
  deletePricingGroup,
  deletePricingStrategy,
  fetchPricingGroups,
  fetchPricingStrategies,
  savePricingGroup,
  savePricingStrategies,
} from '@market/api.js';
import { currencyContext, membershipMap, normalizeStrategy } from '@market/pricer.js';
import { game } from '@market/game.js';
import { authUid, getBearer } from '../../stores/auth.js';
import { authSession } from '../../stores/session.js';
import { createTabCache } from '../../lib/tab-cache.js';

import { rememberedComp } from '../inventory/price-memo.js';
import * as local from './pricer-local.js';

const pricingCache = createTabCache();

/**
 * The seller's strategies, pricing groups and memberships: one source for
 * the listings board and the Pricer tab (MyPokoin desk). Every change
 * refreshes it. In the layout preview (`preview`), every save, move and
 * apply runs on fixture state (`pricer-local.js`) and never calls the API.
 *
 * options: { preview, previewState: { strategies, groups, pairs },
 *            previewComps, pricerSettings, currencyRate,
 *            rows: () => rows, setRows(rows) }
 */
export function createPricing(options = {}) {
  const preview = Boolean(options.preview);
  // The preview's source of truth is a plain object, so a change reads its
  // own result at once (signal writes apply on the next flush).
  let previewState = preview
    ? { strategies: [], groups: [], pairs: [], ...(options.previewState || {}) }
    : null;
  // The cached session uid and restored Firebase uid refer to the same seller,
  // so Firebase finishing hydration during `getBearer()` must never discard
  // the strategies/groups response we just fetched (same invariant as Inventory.jsx).
  const sellerUid = () => authUid() || authSession()?.uid || '';
  const cached = preview ? null : pricingCache.get(untrack(sellerUid));
  const first = preview ? local.snapshot(previewState) : cached?.data || { strategies: [], groups: [], memberships: [] };
  const [strategies, setStrategies] = createSignal(first.strategies);
  const [groups, setGroups] = createSignal(first.groups);
  const [pairs, setPairs] = createSignal(first.memberships);
  const [loaded, setLoaded] = createSignal(preview || Boolean(cached));
  const [error, setError] = createSignal('');
  // The seller's display currency and the edge's fresh ECB rate beside it;
  // every strategies answer carries both, and a settings save updates them.
  const [pricerSettings, setPricerSettings] = createSignal(options.pricerSettings || cached?.settings || {});
  const [currencyRate, setCurrencyRate] = createSignal(options.currencyRate ?? cached?.rate ?? null);
  const currencyCtx = createMemo(() => currencyContext(pricerSettings(), currencyRate()));
  // Bumped on every change: dry runs re-plan on it.
  const [version, setVersion] = createSignal(0);
  let versionValue = 0;
  const memberships = createMemo(() => membershipMap(pairs()));

  function bump() {
    versionValue += 1;
    setVersion(versionValue);
  }

  const pendingDeleteIds = new Set();

  function publish(data) {
    if (data.strategies) {
      const filtered = pendingDeleteIds.size
        ? data.strategies.filter((entry) => !pendingDeleteIds.has(entry.id))
        : data.strategies;
      setStrategies(() => filtered);
    }
    if (data.groups) setGroups(() => data.groups);
    if (data.memberships) setPairs(() => data.memberships);
    bump();
  }

  function commitPreview(state) {
    previewState = state;
    publish(local.snapshot(state));
  }

  /** Reload everything; answers the strategies response (it carries pricerSettings and currencyRate). */
  async function refresh({ force = false } = {}) {
    if (preview) {
      publish(local.snapshot(previewState));
      return null;
    }
    const startUid = sellerUid();
    const stored = startUid ? pricingCache.get(startUid) : null;
    if (!force && stored && pricingCache.fresh(startUid)) {
      publish(stored.data);
      setPricerSettings(() => stored.settings);
      setCurrencyRate(() => stored.rate);
      setLoaded(true);
      return stored.answer;
    }
    let strategyData;
    let groupData;
    try {
      const token = await getBearer();
      [strategyData, groupData] = await Promise.all([fetchPricingStrategies(token), fetchPricingGroups(token)]);
    } catch (err) {
      setError(err.message || 'Could not load your pricing groups.');
      throw err;
    }
    const endUid = sellerUid();
    if (!endUid || (startUid && endUid !== startUid)) return null;
    const data = {
      strategies: strategyData.strategies || [],
      groups: groupData.groups || strategyData.groups || [],
      memberships: groupData.memberships || [],
    };
    pricingCache.set(endUid, { data, settings: strategyData.pricerSettings || {}, rate: strategyData.currencyRate ?? null, answer: strategyData });
    publish(data);
    setPricerSettings(() => strategyData.pricerSettings || {});
    setCurrencyRate(() => strategyData.currencyRate ?? null);
    setError('');
    setLoaded(true);
    return strategyData;
  }

  async function settle(data) {
    publish(data);
    // Strategy "Used by" names and group counts follow the change.
    await refresh({ force: true }).catch((err) => setError(err.message || 'Could not reload your pricing groups.'));
    return data;
  }

  /** savePricingGroup: answers `{ groupId, added, removed, groups, memberships }`. */
  async function saveGroup(body) {
    if (preview) {
      const answer = local.saveGroup(previewState, body);
      commitPreview(answer.state);
      return { groupId: answer.groupId, added: answer.added, removed: answer.removed };
    }
    const token = await getBearer();
    return settle(await savePricingGroup(body, token));
  }

  async function deleteGroup(id) {
    if (preview) {
      commitPreview(local.deleteGroup(previewState, id));
      return {};
    }
    const token = await getBearer();
    return settle(await deletePricingGroup(id, token));
  }

  /** savePricingStrategies({ strategy }): answers the saved id. */
  async function saveStrategy(input) {
    const strategy = normalizeStrategy(input);
    if (preview) {
      const answer = local.saveStrategy(previewState, strategy);
      commitPreview(answer.state);
      return answer.savedId;
    }
    const token = await getBearer();
    const data = await settle(await savePricingStrategies({ strategy }, token));
    return data.savedId || strategy.id;
  }

  async function deleteStrategy(id) {
    if (preview) {
      commitPreview(local.deleteStrategy(previewState, id));
      return;
    }
    const uid = sellerUid();
    const prevList = untrack(strategies);
    const removedIdx = prevList.findIndex((entry) => entry.id === id);
    const removedEntry = removedIdx >= 0 ? prevList[removedIdx] : null;
    pendingDeleteIds.add(id);
    setError('');
    setStrategies((list) => list.filter((entry) => entry.id !== id));
    const cached = pricingCache.get(uid);
    if (cached?.data?.strategies) {
      pricingCache.set(uid, {
        ...cached,
        data: { ...cached.data, strategies: cached.data.strategies.filter((entry) => entry.id !== id) },
      });
    }
    bump();

    // Finish deletion in the background so the strategy disappears immediately.
    void (async () => {
      try {
        const token = await getBearer();
        const data = await deletePricingStrategy(id, token);
        pendingDeleteIds.delete(id);
        if (sellerUid() !== uid) return;
        publish(data);
        if (pendingDeleteIds.size === 0) {
          await refresh({ force: true }).catch((err) => setError(err.message || 'Could not reload your pricing groups.'));
        }
      } catch (err) {
        pendingDeleteIds.delete(id);
        if (sellerUid() === uid) {
          pricingCache.delete(uid);
          if (removedEntry) {
            setStrategies((list) => {
              if (list.some((entry) => entry.id === id)) return list;
              const next = list.slice();
              next.splice(Math.min(removedIdx, next.length), 0, removedEntry);
              return next;
            });
            bump();
          }
          setError(err.message || 'Could not delete the strategy.');
        }
      }
    })();
  }

  /**
   * applyPricing({ groupId, listingIds?, dryRun } | { strategyId, listingIds, dryRun }).
   * A real apply refreshes groups and the board.
   */
  async function apply(body) {
    if (preview) {
      const answer = local.applyPricingLocal(previewState, untrack(() => options.rows?.() || []), options.previewComps || {}, body);
      if (!body.dryRun) {
        options.setRows?.(answer.rows);
        commitPreview(answer.state);
      }
      const { state: _state, rows: _rows, ...result } = answer;
      return result;
    }
    const token = await getBearer();
    const result = await applyPricing(body, token);
    if (!body.dryRun) await refresh({ force: true }).catch((err) => setError(err.message || 'Could not reload your pricing groups.'));
    return result;
  }

  /**
   * A row's price-check entry without a request: the fixture's in preview,
   * else whatever the board already loaded for its market column (or null).
   */
  const compFor = preview ? local.compLookup(options.previewComps || {}) : (row) => rememberedComp(row, untrack(() => game().id));

  return {
    preview,
    compFor,
    strategies,
    groups,
    pairs,
    memberships,
    pricerSettings,
    setPricerSettings: (value) => { pricingCache.delete(sellerUid()); setPricerSettings(value); },
    currencyRate,
    setCurrencyRate: (value) => { pricingCache.delete(sellerUid()); setCurrencyRate(value); },
    currencyCtx,
    loaded,
    error,
    version,
    refresh,
    saveGroup,
    deleteGroup,
    saveStrategy,
    deleteStrategy,
    apply,
  };
}
