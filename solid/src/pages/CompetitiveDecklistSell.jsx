import { createEffect, createMemo, createSignal, For, Show } from 'solid-js';
import { useLocation, useParams } from '@solidjs/router';
import {
  createListing,
  fetchCheapestPrices,
  fetchExactNameCards,
  fetchPriceCheck,
  fetchPricingStrategies,
  fetchSellerBoxSlots,
  fetchSellerSettings,
  imageSrc,
  savePricingStrategies,
} from '@market/api.js';
import { priceCheckItem, priceCheckKey } from '@market/inventory-price.js';
import {
  currencyContext,
  normalizeStrategy,
  rememberStrategyVisual,
  strategyComp,
  strategyTarget,
  strategyZeroOnly,
} from '@market/pricer.js';
import {
  cardImageSrc,
  fetchCompetitiveDecklist,
  limitlessUrl,
  placeSuffix,
} from '@market/competitive.js';
import {
  buildDeckSellRows,
  computeSellPricePkn,
  livePriceFields,
  nextDeckSellSort,
  normalizeDeckSections,
  sortDeckSellRows,
} from '@market/decklist-commerce.js';
import { game, gameHref } from '@market/game.js';
import { inventoryBooks } from '@market/inventory-book.js';
import {
  formatPkn,
  listingPriceToPkn,
  moneyFromPkn,
  parseListAmount,
} from '@market/pkn.js';
import { formatSellerPrice } from '@market/seller-currency.js';
import { recordSellerJob } from '@market/seller-power-tools.js';
import SellPriceSource from '../components/SellPriceSource.jsx';
import CardArt from '../components/CardArt.jsx';
import { createViewMorph } from '../lib/view-morph.js';
import ThumbZoom from '../components/ThumbZoom.jsx';
import { CompLoading, EmptyDecklistPanel, Flag, NotInSnapshot, PlaceBadge, useAsync } from '../components/CompetitiveNav.jsx';
import {
  SELL_CONDITIONS,
  SELL_LANGUAGES,
  SellConditionPick,
  SellCountryPick,
  SellExpansionPick,
  SellFinishPick,
  SellLangPick,
  SellLocationPick,
} from '../components/desk/DeckSellPickers.jsx';
import {
  QUICK_PRICE_PRESETS,
  SellPricingPick,
  SellStrategyModal,
} from '../components/desk/SellPricingControl.jsx';
import { accountProfile } from '../stores/account.js';
import { authUid, authUser, getBearer, signedIn } from '../stores/auth.js';
import { sellerCurrency } from '../stores/buyer.js';

const CONDITION_CODES = SELL_CONDITIONS.map((c) => c.value);


function draftStorageKey(gameId, decklistId) {
  return `pokoin.decklistSell.${gameId || 'pokemon'}.${decklistId || ''}`;
}

function pknToInputValue(pkn, cur) {
  const n = Number(pkn);
  if (!Number.isFinite(n) || n <= 0) return '';
  if (cur === 'PKN') return String(Math.round(n));
  // The amount a buyer pays (whole euro cents, then the seller's currency), as the price labels show it.
  const amount = Number(moneyFromPkn(n, cur)?.amount);
  if (!(amount > 0)) return '';
  return amount >= 100 ? String(Math.round(amount)) : amount.toFixed(2).replace(/\.00$/, '');
}

function inputValueToPkn(raw, cur) {
  const amt = parseListAmount(raw);
  if (!Number.isFinite(amt) || amt <= 0) return 0;
  const pkn = listingPriceToPkn(amt, cur);
  return Number.isFinite(pkn) && pkn > 0 ? Math.max(1, Math.round(pkn)) : 0;
}

function pickHeroCards(list, deckName = '') {
  if (!list.length) return [];
  const needle = String(deckName || '').trim().toLowerCase().split(/\s+/)[0] || '';
  return list
    .map((row, idx) => {
      const lower = String(row.name || '').toLowerCase();
      const nameMatch = needle.length >= 3 && lower.includes(needle) ? 500 : 0;
      const isLead = /pok|leader/i.test(String(row.section || '')) ? 80 : 0;
      const isEx = /\b(ex|vstar|vmax|gx)\b/i.test(row.name || '') ? 25 : 0;
      return { row, score: nameMatch + isLead + isEx + (Number(row.pricePkn) || 0) * 0.05 - idx * 0.1 };
    })
    .sort((a, b) => b.score - a.score)
    .slice(0, 3)
    .map((x) => x.row);
}

/** /marketplace/competitive/decklists/:decklistId/sell — Compact, visual ScanDesk-style finalize workspace. */
function sectionToneClass(section) {
  const k = String(section || '').trim().toLowerCase();
  if (k.includes('pok') || k.includes('leader')) return 'sec-pokemon';
  if (k.includes('train') || k.includes('event') || k.includes('char')) return 'sec-trainer';
  if (k.includes('energ') || k.includes('stage')) return 'sec-energy';
  return 'sec-other';
}

function BoltIcon() {
  return <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path fill="currentColor" d="M9.3 1.5 3.5 9h4.1l-1 5.5L12.5 7H8.4l.9-5.5Z" /></svg>;
}

function CheckIcon() {
  return <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M3 8.5 6.5 12 13 4.5" /></svg>;
}

function RefreshIcon() {
  return <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" d="M13 8a5 5 0 1 1-1.4-3.5M13 2.5v3h-3" /></svg>;
}

function GridIcon() {
  return <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><rect x="2" y="2" width="5" height="5" rx="1.2" fill="currentColor" /><rect x="9" y="2" width="5" height="5" rx="1.2" fill="currentColor" /><rect x="2" y="9" width="5" height="5" rx="1.2" fill="currentColor" /><rect x="9" y="9" width="5" height="5" rx="1.2" fill="currentColor" /></svg>;
}

function TableIcon() {
  return <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" d="M2.5 4h11M2.5 8h11M2.5 12h11" /></svg>;
}

export default function CompetitiveDecklistSell() {
  const params = useParams();
  const location = useLocation();
  const res = useAsync(() => [game().id, params.decklistId], ([, id]) => fetchCompetitiveDecklist(id));

  const [view, setView] = createSignal('grid'); // 'grid' | 'table'
  const morph = createViewMorph();
  const chooseView = (next) => morph.turn(() => setView(next));
  const [rows, setRows] = createSignal([]);
  const [picked, setPicked] = createSignal(new Set());
  const [pricingLoaded, setPricingLoaded] = createSignal(false);

  // Batch defaults
  const [defCondition, setDefCondition] = createSignal('NM');
  const [defLanguage, setDefLanguage] = createSignal('EN');
  const [defFinish, setDefFinish] = createSignal('standard');
  const [defLocation, setDefLocation] = createSignal('');
  const [priceChoice, setPriceChoice] = createSignal('preset:match');
  const [shipFrom, setShipFrom] = createSignal('DK');
  const [savedBoxes, setSavedBoxes] = createSignal([]);
  const [pricingData, setPricingData] = createSignal(null);
  const [localStrategies, setLocalStrategies] = createSignal([]);
  const [pricingBusy, setPricingBusy] = createSignal(false);
  const [strategyModal, setStrategyModal] = createSignal(null); // { mode: 'create'|'edit'|'inspect', strategy?, preset? }

  // Inline catalog matcher for unmatched rows
  const [matchingKey, setMatchingKey] = createSignal('');
  const [matchLoading, setMatchLoading] = createSignal(false);
  const [matchCandidates, setMatchCandidates] = createSignal([]);

  // Submit state
  const [submitting, setSubmitting] = createSignal(false);
  const [progress, setProgress] = createSignal({ done: 0, total: 0 });
  const [error, setError] = createSignal('');
  const [notice, setNotice] = createSignal('');
  const [showRemoved, setShowRemoved] = createSignal(false);
  const [tableSort, setTableSort] = createSignal({ key: '', dir: 'asc' });

  const cur = () => sellerCurrency() || 'EUR';
  const pricingCtx = createMemo(() => currencyContext(pricingData()?.pricerSettings, pricingData()?.currencyRate));
  const allStrategies = createMemo(() => [
    ...(pricingData()?.strategies || []),
    ...localStrategies(),
  ]);
  const allGroups = createMemo(() => pricingData()?.groups || []);

  function presetModeOf(choice = priceChoice()) {
    const raw = String(choice || 'preset:match');
    const hit = QUICK_PRICE_PRESETS.find((p) => p.id === raw || p.mode === raw);
    return hit ? hit.mode : 'match';
  }

  function resolveSelectedStrategy(choice = priceChoice()) {
    const raw = String(choice || '');
    if (raw.startsWith('strategy:')) {
      const id = raw.slice('strategy:'.length);
      return allStrategies().find((s) => String(s.id) === id) || null;
    }
    if (raw.startsWith('group:')) {
      const gid = raw.slice('group:'.length);
      const grp = allGroups().find((g) => String(g.id) === gid);
      if (grp?.strategyId) {
        return allStrategies().find((s) => String(s.id) === String(grp.strategyId)) || null;
      }
    }
    return null;
  }

  function computeFallbackRowPrice(row, choice = priceChoice()) {
    const strat = resolveSelectedStrategy(choice);
    if (strat) {
      const base = row.liveLowPkn || row.refPkn || 0;
      const target = base > 0 ? strategyTarget(base, strat) : null;
      if (target != null && target > 0) return Math.max(1, Math.round(target));
    }
    return computeSellPricePkn(row, presetModeOf(choice));
  }

  createEffect(() => res.data()?.decklist?.deckName, (name) => {
    document.title = `Sell ${name || 'Decklist'} · Pokoin`;
  });

  async function loadSellerPricing() {
    if (!signedIn()) {
      setPricingData(null);
      return null;
    }
    try {
      const data = await fetchPricingStrategies(await getBearer());
      setPricingData(data);
      return data;
    } catch (_) {
      return null;
    }
  }

  createEffect(() => [signedIn(), authUid()], ([isIn, uid]) => {
    if (!isIn) {
      setSavedBoxes([]);
      setPricingData(null);
      return;
    }
    getBearer()
      .then(async (t) => {
        const [s, boxData, pricer] = await Promise.all([
          fetchSellerSettings(t).catch(() => null),
          uid ? fetchSellerBoxSlots(uid, t).catch(() => null) : Promise.resolve(null),
          fetchPricingStrategies(t).catch(() => null),
        ]);
        const cc = String(s?.shipFromCountry || s?.country || '').trim().toUpperCase();
        if (/^[A-Z]{2}$/.test(cc) && cc !== 'EU') setShipFrom(cc);
        if (Array.isArray(boxData?.boxes)) {
          setSavedBoxes(boxData.boxes.filter((b) => String(b?.box || '').trim()));
        }
        if (pricer) setPricingData(pricer);
      })
      .catch(() => {});
  });

  createEffect(
    () => res.data()?.decklist?.id,
    (deckId) => {
      const payload = res.data();
      setError('');
      setNotice('');
      setPicked(new Set());
      setPricingLoaded(false);
      setMatchingKey('');
      setMatchCandidates([]);

      if (!deckId || !payload) {
        setRows([]);
        return undefined;
      }

      const sections = normalizeDeckSections(payload);
      let initial = buildDeckSellRows(sections, {}, {
        condition: defCondition(),
        language: defLanguage(),
        foilState: defFinish(),
        location: defLocation(),
        priceMode: presetModeOf(),
      });

      try {
        const raw = sessionStorage.getItem(draftStorageKey(game().id, deckId));
        if (raw) {
          const saved = JSON.parse(raw);
          if (saved && Array.isArray(saved.rows) && saved.rows.length) {
            const byKey = new Map(saved.rows.map((r) => [r.key, r]));
            initial = initial.map((row) => {
              const prev = byKey.get(row.key);
              if (!prev) return row;
              return {
                ...row,
                cardId: prev.cardId || row.cardId,
                set: prev.set || row.set,
                setFullName: prev.setFullName || '',
                num: prev.num || row.num,
                scanUrl: prev.scanUrl || row.scanUrl,
                matched: Boolean(prev.cardId || row.cardId),
                qty: Math.max(1, Math.min(99, Math.trunc(Number(prev.qty) || row.qty))),
                condition: CONDITION_CODES.includes(prev.condition) ? prev.condition : row.condition,
                language: SELL_LANGUAGES.includes(prev.language) ? prev.language : row.language,
                foilState: prev.foilState || row.foilState,
                location: typeof prev.location === 'string' ? prev.location : row.location,
                pricePkn: Number(prev.pricePkn) > 0 ? Math.round(Number(prev.pricePkn)) : row.pricePkn,
                priceTouched: Boolean(prev.priceTouched),
                included: typeof prev.included === 'boolean' ? prev.included : row.included,
              };
            });
            if (typeof saved.location === 'string') setDefLocation(saved.location);
            if (saved.priceChoice) setPriceChoice(saved.priceChoice); else if (saved.priceMode) setPriceChoice(`preset:${saved.priceMode}`);
          }
        }
      } catch (_) {
        // ignore
      }

      setRows(initial);

      const ids = [...new Set(initial.map((r) => r.cardId).filter(Boolean))];
      if (!ids.length) {
        setPricingLoaded(true);
        return undefined;
      }
      let cancelled = false;
      fetchCheapestPrices(ids)
        .then((prices) => {
          if (cancelled) return;
          setRows((current) => current.map((row) => {
            const live = prices[row.cardId];
            const next = live ? { ...row, ...livePriceFields(live) } : { ...row };
            if (!row.priceTouched) {
              next.pricePkn = computeFallbackRowPrice(next);
            }
            return next;
          }));
          setPricingLoaded(true);
        })
        .catch(() => {
          if (!cancelled) setPricingLoaded(true);
        });

      return () => { cancelled = true; };
    },
  );

  const isEnergyRow = (r) => String(r?.section || '').trim().toLowerCase() === 'energy';
  const activeRows = createMemo(() => rows().filter((r) => r.matched && r.included));
  const sortedActiveRows = createMemo(() => sortDeckSellRows(activeRows(), tableSort().key, tableSort().dir));

  function toggleTableSort(col) {
    setTableSort((curSort) => nextDeckSellSort(curSort, col));
  }

  function sortHeader(col, label, alignRight = false) {
    const active = () => tableSort().key === col;
    const dir = () => (active() ? tableSort().dir : '');
    const ariaSort = () => (!active() ? 'none' : dir() === 'asc' ? 'ascending' : 'descending');
    const colClass = col === 'condition' ? 'col-cond' : col === 'language' ? 'col-lang' : col === 'finish' ? 'col-fin' : col === 'total' ? 'col-tot' : `col-${col}`;
    return (
      <th class={colClass} aria-sort={ariaSort()}>
        <button
          type="button"
          class={['deck-sell-sort-btn', { 'is-active': active(), 'is-right': alignRight }]}
          onClick={() => toggleTableSort(col)}
          title={active() ? `Sorted by ${label} (${dir()}); click to flip or reset` : `Sort by ${label}`}
        >
          <span>{label}</span>
          <svg class="deck-sell-sort-ico" viewBox="0 0 12 12" width="10" height="10" aria-hidden="true">
            <path
              class={['sort-up', { 'is-on': active() && dir() === 'asc' }]}
              d="M6 2.1 9.1 5.2H2.9L6 2.1Z"
              fill="currentColor"
            />
            <path
              class={['sort-down', { 'is-on': active() && dir() === 'desc' }]}
              d="M6 9.9 2.9 6.8h6.2L6 9.9Z"
              fill="currentColor"
            />
          </svg>
        </button>
      </th>
    );
  }
  const removedRows = createMemo(() => rows().filter((r) => r.matched && !r.included));
  const unmatchedRows = createMemo(() => rows().filter((r) => !r.matched));
  const activeEnergyRows = createMemo(() => activeRows().filter((r) => isEnergyRow(r) && r.status !== 'listed'));
  const removedEnergyRows = createMemo(() => removedRows().filter(isEnergyRow));
  const activeEnergyCopies = createMemo(() => activeEnergyRows().reduce((sum, r) => sum + r.qty, 0));
  const removedEnergyCopies = createMemo(() => removedEnergyRows().reduce((sum, r) => sum + r.qty, 0));

  const readyRows = createMemo(() => activeRows().filter((r) => r.status !== 'listed' && r.qty > 0 && r.pricePkn > 0));
  const invalidRows = createMemo(() => activeRows().filter((r) => r.status !== 'listed' && (r.qty <= 0 || r.pricePkn <= 0)));
  const listedCount = createMemo(() => activeRows().filter((r) => r.status === 'listed').length);

  const totalCopies = createMemo(() => readyRows().reduce((sum, r) => sum + r.qty, 0));
  const totalPkn = createMemo(() => readyRows().reduce((sum, r) => sum + r.qty * r.pricePkn, 0));
  const heroCards = createMemo(() => pickHeroCards(rows(), res.data()?.decklist?.deckName));

  function updateRow(key, patch) {
    setRows((list) => list.map((row) => (row.key === key ? { ...row, ...patch } : row)));
  }

  /** Takes a shown price over as the seller's own; the box lights up for a moment. */
  const [taken, setTaken] = createSignal('');
  function usePrice(key, pricePkn) {
    updateRow(key, { pricePkn, priceTouched: true });
    setTaken('');
    requestAnimationFrame(() => setTaken(key));
  }

  function togglePick(key) {
    setPicked((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }

  function toggleAllPicked(checked) {
    setPicked(checked ? new Set(activeRows().map((r) => r.key)) : new Set());
  }

  function applyDefaultsToScope(scope = 'auto') {
    const sel = picked();
    const targetKeys = (scope === 'selected' || (scope === 'auto' && sel.size > 0)) ? sel : null;
    const cond = defCondition();
    const lang = defLanguage();
    const foil = defFinish();
    const loc = defLocation();
    const choice = priceChoice();

    setRows((list) => list.map((row) => {
      if (!row.matched || !row.included || row.status === 'listed') return row;
      if (targetKeys && !targetKeys.has(row.key)) return row;
      const updated = {
        ...row,
        condition: cond,
        language: lang,
        foilState: foil,
        location: loc,
        priceTouched: false,
      };
      updated.pricePkn = computeFallbackRowPrice(updated, choice);
      return updated;
    }));
  }

  async function repriceScope(nextChoice = priceChoice()) {
    setPriceChoice(nextChoice);
    const sel = picked();
    const targetKeys = sel.size > 0 ? sel : null;
    const strat = resolveSelectedStrategy(nextChoice);

    // Immediate local pass so prices update instantaneously
    setRows((list) => list.map((row) => {
      if (!row.matched || !row.included || row.status === 'listed') return row;
      if (targetKeys && !targetKeys.has(row.key)) return row;
      return {
        ...row,
        priceTouched: false,
        pricePkn: computeFallbackRowPrice(row, nextChoice),
      };
    }));

    // If a real Pokoin strategy is selected and the seller is signed in, evaluate live market comps via fetchPriceCheck
    if (!strat || !signedIn()) return;
    const targets = activeRows().filter((r) => r.status !== 'listed' && r.cardId && (!targetKeys || targetKeys.has(r.key)));
    if (!targets.length) return;
    setPricingBusy(true);
    try {
      const token = await getBearer();
      const zeroOnly = strategyZeroOnly(strat);
      const compMap = new Map();
      for (let i = 0; i < targets.length; i += 40) {
        const chunk = targets.slice(i, i + 40);
        const items = chunk.map((r) => priceCheckItem({
          cardId: r.cardId,
          language: r.language,
          condition: r.condition,
          foilState: r.foilState,
        }));
        const resCheck = await fetchPriceCheck(items, token, { game: game().id, zeroOnly }).catch(() => null);
        for (const entry of resCheck?.results || []) {
          const k = priceCheckKey(entry);
          if (k) compMap.set(k, entry);
        }
      }
      if (compMap.size > 0) {
        setRows((list) => list.map((row) => {
          if (!row.matched || !row.included || row.status === 'listed' || row.priceTouched) return row;
          if (targetKeys && !targetKeys.has(row.key)) return row;
          const k = priceCheckKey({
            cardId: row.cardId,
            language: row.language,
            condition: row.condition,
            foilState: row.foilState,
          });
          const comp = compMap.get(k);
          const target = comp ? strategyTarget(strategyComp(comp, strat), strat) : null;
          if (target != null && target > 0) {
            return { ...row, pricePkn: Math.max(1, Math.round(target)) };
          }
          return row;
        }));
      }
    } finally {
      setPricingBusy(false);
    }
  }

  function openInspectCurrent() {
    const strat = resolveSelectedStrategy();
    if (strat) {
      setStrategyModal({ mode: 'edit', strategy: strat });
      return;
    }
    const mode = presetModeOf();
    const preset = QUICK_PRICE_PRESETS.find((p) => p.mode === mode) || QUICK_PRICE_PRESETS[0];
    setStrategyModal({ mode: 'inspect', preset });
  }

  async function saveStrategyFromModal(draft) {
    const normalized = normalizeStrategy(draft);
    if (signedIn()) {
      const data = await savePricingStrategies({ strategy: normalized }, await getBearer());
      const savedId = data?.savedId || normalized.id;
      if (savedId) rememberStrategyVisual(savedId, { icon: normalized.icon, color: normalized.color });
      await loadSellerPricing();
      return savedId;
    }
    const id = normalized.id || `local-${Date.now().toString(36)}`;
    rememberStrategyVisual(id, { icon: normalized.icon, color: normalized.color });
    const saved = { ...normalized, id, _local: true };
    setLocalStrategies((prev) => {
      const exists = prev.some((s) => String(s.id) === String(id));
      return exists ? prev.map((s) => (String(s.id) === String(id) ? saved : s)) : [...prev, saved];
    });
    return id;
  }

  function handleStrategySaved(saved) {
    setStrategyModal(null);
    if (saved?.id) {
      void repriceScope(`strategy:${saved.id}`);
    }
  }

  const inspectSamples = createMemo(() => {
    const modal = strategyModal();
    if (!modal || modal.mode !== 'inspect') return [];
    const mode = modal.preset?.mode || 'match';
    return activeRows()
      .slice()
      .sort((a, b) => (b.liveLowPkn || b.refPkn || 0) - (a.liveLowPkn || a.refPkn || 0))
      .slice(0, 4)
      .map((r) => {
        const basePkn = mode === 'market' ? (r.refPkn || r.liveLowPkn || 0) : (r.liveLowPkn || r.refPkn || 0);
        const resultPkn = computeSellPricePkn(r, mode);
        return { name: r.name, set: r.set, num: r.num, scanUrl: r.scanUrl, basePkn, resultPkn };
      });
  });

  function removeSelected() {
    const sel = picked();
    if (!sel.size) return;
    setRows((list) => list.map((row) => (sel.has(row.key) && row.status !== 'listed' ? { ...row, included: false } : row)));
    setPicked(new Set());
  }

  function removeEnergy() {
    const keys = new Set(activeEnergyRows().map((r) => r.key));
    if (!keys.size) return;
    setRows((list) => list.map((row) => (keys.has(row.key) ? { ...row, included: false } : row)));
    setPicked((prev) => {
      const next = new Set(prev);
      for (const k of keys) next.delete(k);
      return next;
    });
  }

  function restoreEnergy() {
    const keys = new Set(removedEnergyRows().map((r) => r.key));
    if (!keys.size) return;
    setRows((list) => list.map((row) => (keys.has(row.key) ? { ...row, included: true } : row)));
  }

  function persistDraftForAuth() {
    const deckId = res.data()?.decklist?.id;
    if (!deckId) return;
    try {
      sessionStorage.setItem(draftStorageKey(game().id, deckId), JSON.stringify({
        location: defLocation(),
        priceMode: presetModeOf(),
        rows: rows().map((r) => ({
          key: r.key,
          cardId: r.cardId,
          set: r.set,
          setFullName: r.setFullName || '',
          num: r.num,
          scanUrl: r.scanUrl,
          qty: r.qty,
          condition: r.condition,
          language: r.language,
          foilState: r.foilState,
          location: r.location,
          pricePkn: r.pricePkn,
          priceTouched: r.priceTouched,
          included: r.included,
        })),
      }));
    } catch (_) {
      // ignore
    }
  }

  async function applyPrintingPick(row, card) {
    const cid = String(card?.id || '');
    if (!cid) return;
    const scan = imageSrc(card, 'grid') || card.imageUrl || card.gridImageUrl || row.scanUrl;
    const live = livePriceFields((await fetchCheapestPrices([cid]))[cid]);
    const nextPrice = computeFallbackRowPrice({ ...row, ...live });
    updateRow(row.key, {
      cardId: cid,
      matched: true,
      included: true,
      scanUrl: scan,
      ...live,
      pricePkn: row.priceTouched ? row.pricePkn : (nextPrice || row.pricePkn),
      set: card.set || row.set,
      setFullName: card.set || '',
      num: card.number || row.num,
    });
  }

  async function openCatalogMatch(row) {
    if (matchingKey() === row.key) {
      setMatchingKey('');
      setMatchCandidates([]);
      return;
    }
    setMatchingKey(row.key);
    setMatchLoading(true);
    setMatchCandidates([]);
    try {
      const found = await fetchExactNameCards(row.name, { limit: 24 });
      setMatchCandidates((found || []).slice(0, 12));
    } catch (_) {
      setMatchCandidates([]);
    } finally {
      setMatchLoading(false);
    }
  }

  async function pickCatalogMatch(row, card) {
    await applyPrintingPick(row, card);
    setMatchingKey('');
    setMatchCandidates([]);
  }

  async function submitListings() {
    const plan = readyRows();
    if (!plan.length || submitting()) return;
    setError('');
    setNotice('');
    setSubmitting(true);
    setProgress({ done: 0, total: plan.length });

    const startedAt = Date.now();
    const errors = [];
    let succeeded = 0;
    let listedCopies = 0;

    try {
      const token = await getBearer();
      const profile = accountProfile();
      const sellerName = profile?.username || profile?.displayName || authUser()?.displayName || 'Pokoin seller';
      const country = shipFrom() || 'DK';

      for (let i = 0; i < plan.length; i += 1) {
        const item = plan[i];
        updateRow(item.key, { status: 'listing', error: '' });
        try {
          await createListing({
            cardId: item.cardId,
            sellerName,
            sellerCountry: country,
            shipFromCountry: country,
            condition: item.condition,
            language: item.language,
            pricePkn: item.pricePkn,
            quantityAvailable: item.qty,
            reverse: item.foilState === 'reverse',
            firstEdition: false,
            foilState: item.foilState,
            location: String(item.location || '').trim(),
            source: 'decklist_sell',
          }, token);
          updateRow(item.key, { status: 'listed', error: '' });
          succeeded += 1;
          listedCopies += item.qty;
        } catch (err) {
          const msg = err?.message || 'Failed to list';
          updateRow(item.key, { status: 'error', error: msg });
          errors.push(`${item.name}: ${msg}`);
        }
        setProgress({ done: i + 1, total: plan.length });
      }

      if (succeeded > 0) {
        inventoryBooks.markStale();
        try {
          sessionStorage.removeItem(draftStorageKey(game().id, res.data()?.decklist?.id));
        } catch (_) {}
        recordSellerJob({
          kind: 'quantity',
          title: `Sell Decklist · ${res.data()?.decklist?.deckName || params.decklistId}`,
          channel: 'Pokoin',
          total: plan.length,
          succeeded,
          failed: errors.length,
          durationMs: Date.now() - startedAt,
          summary: `Listed ${succeeded}/${plan.length} cards (${listedCopies} copies)`,
          errors,
        });
        setNotice(`Listed ${succeeded} of ${plan.length} cards (${listedCopies} copies) to your Pokoin inventory.`);
      }
      if (errors.length) {
        setError(`${errors.length} failed: ${errors.slice(0, 3).join(' · ')}`);
      }
    } catch (err) {
      setError(err?.message || 'Could not submit listings.');
    } finally {
      setSubmitting(false);
    }
  }

  const signInHref = () => `/auth?from=${encodeURIComponent(location.pathname + location.search)}`;

  return (
    <Show when={!res.loading()} fallback={<div class="page desk deck-sell-page"><CompLoading /></div>}>
      <Show when={res.data()} fallback={<NotInSnapshot>That decklist was not found.</NotInSnapshot>}>
        {(payload) => {
          const list = () => payload().decklist;
          const hasRows = () => normalizeDeckSections(payload()).length > 0;
          const backHref = () => gameHref(`/marketplace/competitive/decklists/${list().id}`);
          const archetypeHref = () => (list().deck ? gameHref(`/marketplace/competitive/decks/${list().deck}`) : '');
          const limitlessHref = () => limitlessUrl(list().sourceUrl, game().id);
          const scopeLabel = () => (picked().size > 0 ? `selected (${picked().size})` : `all (${activeRows().length})`);
          const leadArt = () => (heroCards()[0] ? cardImageSrc(heroCards()[0]) : '');

          return (
            <div class="page desk deck-sell-page" ref={morph.ref}>
              {/* Modern Visual Sell Hero — compact, artwork-backed, zero redundant CompetitiveNav bloat */}
              <header
                class="deck-sell-hero"
                style={leadArt() ? { '--sell-hero-art': `url("${leadArt()}")` } : undefined}
              >
                <div class="deck-sell-hero-left">
                  <Show when={heroCards().length > 0}>
                    <div class="deck-sell-mini-fan" aria-hidden="true">
                      <For each={heroCards()}>
                        {(c, idx) => (
                          <div class={`deck-sell-fan-card is-pos-${idx()}`}>
                            <CardArt src={cardImageSrc(c)} alt="" />
                          </div>
                        )}
                      </For>
                    </div>
                  </Show>
                  <div class="deck-sell-hero-copy">
                    <div class="deck-sell-hero-top">
                      <a class="deck-sell-back-pill" href={backHref()}>← Decklist</a>
                      <span class="deck-sell-badge">Batch Sell</span>
                      <Show when={list().place}>
                        <PlaceBadge place={list().place} label={`${list().place}${placeSuffix(list().place)}`} />
                      </Show>
                      <Flag cc={list().flag} />
                      <span class="deck-sell-player">{list().player}{list().eventName ? ` · ${list().eventName}` : ''}</span>
                    </div>
                    <h1 class="deck-sell-title">Sell {list().deckName || 'Decklist'}</h1>
                  </div>
                </div>

                <Show when={hasRows()}>
                  <div class="deck-sell-hero-right">
                    <div class="deck-sell-metrics">
                      <div class="deck-sell-metric is-sky">
                        <strong>{readyRows().length}</strong>
                        <span>cards</span>
                      </div>
                      <i class="deck-sell-sep" aria-hidden="true" />
                      <div class="deck-sell-metric is-violet">
                        <strong>{totalCopies()}</strong>
                        <span>copies</span>
                      </div>
                      <i class="deck-sell-sep" aria-hidden="true" />
                      <div class="deck-sell-metric is-gold">
                        <strong>{totalPkn() > 0 ? formatSellerPrice(totalPkn(), cur()) : '—'}</strong>
                        <span>{totalPkn() > 0 ? formatPkn(totalPkn()) : 'total'}</span>
                      </div>
                    </div>
                  </div>
                </Show>
              </header>

              <Show when={!hasRows()}>
                <EmptyDecklistPanel
                  archetypeHref={archetypeHref()}
                  archetypeLabel={list().deckName}
                  limitlessHref={limitlessHref()}
                />
              </Show>

              <Show when={error()}>
                <div class="deck-action-banner is-err" role="alert">{error()}</div>
              </Show>
              <Show when={notice()}>
                <div class="deck-action-banner is-ok" role="status">
                  <span>{notice()}</span>
                  <div class="deck-banner-links">
                    <a class="deck-banner-cta" href="/mypokoin">Open My Inventory →</a>
                    <a class="deck-banner-cta" href={backHref()}>Back to decklist</a>
                  </div>
                </div>
              </Show>

              <Show when={hasRows()}>
              {/* Unified Compact Command Bar: Batch Defaults + Quick Actions + Selection + Grid/Table */}
              <section class="deck-sell-command" aria-label="Batch defaults and controls">
                <div class="deck-sell-defaults-grid">
                  <div class="deck-sell-field">
                    <span>Condition</span>
                    <SellConditionPick value={defCondition()} onChange={setDefCondition} />
                  </div>
                  <div class="deck-sell-field">
                    <span>Language</span>
                    <SellLangPick value={defLanguage()} onChange={setDefLanguage} />
                  </div>
                  <div class="deck-sell-field">
                    <span>Finish</span>
                    <SellFinishPick value={defFinish()} onChange={setDefFinish} />
                  </div>
                  <div class="deck-sell-field">
                    <span>Location</span>
                    <SellLocationPick
                      value={defLocation()}
                      boxes={savedBoxes()}
                      deckSuggestion={list().deckName ? `Deck · ${list().deckName}` : ''}
                      placeholder="Box A, Binder 1…"
                      onChange={setDefLocation}
                    />
                  </div>
                  <div class="deck-sell-field">
                    <span>Pricing</span>
                    <SellPricingPick
                      value={priceChoice()}
                      strategies={allStrategies()}
                      groups={allGroups()}
                      ctx={pricingCtx()}
                      onChange={(val) => { void repriceScope(val); }}
                      onInspectCurrent={openInspectCurrent}
                      onInspectPreset={(preset) => setStrategyModal({ mode: 'inspect', preset })}
                      onEditStrategy={(strat) => setStrategyModal({ mode: 'edit', strategy: strat })}
                      onCreate={() => setStrategyModal({ mode: 'create', strategy: null })}
                    />
                  </div>
                  <div class="deck-sell-field">
                    <span>Ships from</span>
                    <SellCountryPick value={shipFrom()} onChange={setShipFrom} />
                  </div>
                </div>

                <div class="deck-sell-command-foot">
                  <div class="deck-sell-command-left">
                    <label class="deck-sell-pick-all">
                      <input
                        type="checkbox"
                        checked={activeRows().length > 0 && activeRows().every((r) => picked().has(r.key))}
                        prop:indeterminate={picked().size > 0 && !activeRows().every((r) => picked().has(r.key))}
                        onChange={(e) => toggleAllPicked(e.currentTarget.checked)}
                      />
                      <span>{picked().size > 0 ? `${picked().size} sel` : `All (${activeRows().length})`}</span>
                    </label>
                    <button
                      type="button"
                      class="btn ghost deck-sell-apply-btn is-apply"
                      onClick={() => applyDefaultsToScope('auto')}
                    >
                      <CheckIcon /> Apply {picked().size > 0 ? `(${picked().size})` : ''}
                    </button>
                    <button
                      type="button"
                      class="btn ghost deck-sell-apply-btn is-reprice"
                      onClick={() => { void repriceScope(priceChoice()); }}
                    >
                      <RefreshIcon /> Reprice
                    </button>
                    <Show when={activeEnergyRows().length > 0}>
                      <button
                        type="button"
                        class="btn ghost deck-sell-apply-btn deck-sell-energy-btn"
                        onClick={removeEnergy}
                      >
                        <BoltIcon /> − Energy ({activeEnergyCopies()})
                      </button>
                    </Show>
                    <Show when={activeEnergyRows().length === 0 && removedEnergyRows().length > 0}>
                      <button
                        type="button"
                        class="btn ghost deck-sell-apply-btn deck-sell-energy-restore"
                        onClick={restoreEnergy}
                      >
                        <BoltIcon /> + Energy ({removedEnergyCopies()})
                      </button>
                    </Show>
                    <Show when={picked().size > 0}>
                      <button type="button" class="deck-sell-chip-btn is-danger" onClick={removeSelected}>
                        Remove ({picked().size})
                      </button>
                      <button type="button" class="deck-sell-chip-btn" onClick={() => setPicked(new Set())}>
                        Clear
                      </button>
                    </Show>
                    <Show when={removedRows().length > 0}>
                      <button
                        type="button"
                        class="deck-sell-chip-btn"
                        onClick={() => setShowRemoved((v) => !v)}
                      >
                        {showRemoved() ? 'Hide' : 'Removed'} ({removedRows().length})
                      </button>
                    </Show>
                    <Show when={!pricingLoaded() || pricingBusy()}>
                      <span class="muted deck-sell-sync-note">{pricingBusy() ? 'Applying strategy…' : 'Syncing prices…'}</span>
                    </Show>
                  </div>

                  <div class="deck-view-switch" role="group" aria-label="Finalize view">
                    <button
                      type="button"
                      class={['deck-view-btn', { on: view() === 'grid' }]}
                      onClick={() => chooseView('grid')}
                    >
                      <GridIcon /> Grid
                    </button>
                    <button
                      type="button"
                      class={['deck-view-btn', { on: view() === 'table' }]}
                      onClick={() => chooseView('table')}
                    >
                      <TableIcon /> Table
                    </button>
                  </div>
                </div>
              </section>

              {/* Cards Workspace: Tight Grid or Table */}
              <Show
                when={view() === 'table'}
                fallback={(
                  <div class="deck-sell-grid">
                    <For each={sortedActiveRows()}>
                      {(row) => {
                        const isPicked = () => picked().has(row.key);
                        const isListed = () => row.status === 'listed';
                        const isInvalid = () => !isListed() && (row.qty <= 0 || row.pricePkn <= 0);
                        const linePkn = () => row.qty * row.pricePkn;
                        return (
                          <article
                            class={[
                              'deck-sell-card',
                              sectionToneClass(row.section),
                              { 'is-picked': isPicked(), 'is-listed': isListed(), 'is-invalid': isInvalid() },
                            ]}
                            data-morph-card="true"
                          >
                            <div class="deck-sell-card-art">
                              <CardArt src={cardImageSrc(row)} alt={row.name} morphKey={String(row.key)} />
                              <label class="deck-sell-art-check" title={`Select ${row.name}`}>
                                <input
                                  type="checkbox"
                                  disabled={isListed()}
                                  checked={isPicked()}
                                  onChange={() => togglePick(row.key)}
                                  aria-label={`Select ${row.name}`}
                                />
                              </label>
                              <span class="deck-sell-qty-badge">×{row.qty}</span>
                              <Show
                                when={!isListed()}
                                fallback={<span class="deck-sell-art-listed">✓</span>}
                              >
                                <button
                                  type="button"
                                  class="deck-sell-art-remove"
                                  title="Exclude card from batch"
                                  onClick={() => updateRow(row.key, { included: false })}
                                >
                                  ×
                                </button>
                              </Show>
                            </div>

                            <div class="deck-sell-card-body" data-morph-text="true">
                              <div class="deck-sell-title-row">
                                <strong title={row.name}>{row.name}</strong>
                                <div class="deck-sell-stepper" aria-label={`Quantity for ${row.name}`}>
                                  <button
                                    type="button"
                                    disabled={isListed() || row.qty <= 1}
                                    onClick={() => updateRow(row.key, { qty: Math.max(1, row.qty - 1) })}
                                  >
                                    −
                                  </button>
                                  <input
                                    type="number"
                                    min="1"
                                    max="99"
                                    disabled={isListed()}
                                    value={row.qty}
                                    onInput={(e) => {
                                      const v = Math.max(1, Math.min(99, Math.trunc(Number(e.currentTarget.value) || 1)));
                                      updateRow(row.key, { qty: v });
                                    }}
                                  />
                                  <button
                                    type="button"
                                    disabled={isListed() || row.qty >= 99}
                                    onClick={() => updateRow(row.key, { qty: Math.min(99, row.qty + 1) })}
                                  >
                                    +
                                  </button>
                                </div>
                              </div>

                              <SellExpansionPick
                                row={row}
                                disabled={isListed()}
                                onPickPrinting={(cand) => applyPrintingPick(row, cand)}
                              />

                              <div class="deck-sell-mini-grid">
                                <SellConditionPick
                                  compact
                                  disabled={isListed()}
                                  value={row.condition}
                                  onChange={(val) => updateRow(row.key, { condition: val })}
                                />
                                <SellLangPick
                                  compact
                                  disabled={isListed()}
                                  value={row.language}
                                  onChange={(val) => updateRow(row.key, { language: val })}
                                />
                                <SellFinishPick
                                  compact
                                  disabled={isListed()}
                                  value={row.foilState}
                                  onChange={(val) => updateRow(row.key, { foilState: val })}
                                />
                              </div>

                              <div class="deck-sell-price-input-wrap">
                                <label class={['deck-sell-price-box', { 'is-taken': taken() === row.key }]} title="Your price">
                                  <span class="deck-sell-cur">{cur()}</span>
                                  <input
                                    type="text"
                                    inputmode="decimal"
                                    disabled={isListed()}
                                    placeholder="0.00"
                                    value={pknToInputValue(row.pricePkn, cur())}
                                    onChange={(e) => {
                                      const nextPkn = inputValueToPkn(e.currentTarget.value, cur());
                                      updateRow(row.key, { pricePkn: nextPkn, priceTouched: true });
                                    }}
                                  />
                                </label>
                                <div class="deck-sell-price-meta">
                                  <SellPriceSource row={row} currency={cur()} disabled={isListed()} onUse={(pkn) => usePrice(row.key, pkn)} />
                                  <Show when={linePkn() > 0 && row.qty > 1}>
                                    <strong class="deck-sell-line-tot"><small>×{row.qty}</small> {formatSellerPrice(linePkn(), cur())}</strong>
                                  </Show>
                                </div>
                              </div>

                              <Show when={row.error}>
                                <p class="deck-sell-row-err">{row.error}</p>
                              </Show>
                            </div>
                          </article>
                        );
                      }}
                    </For>
                  </div>
                )}
              >
                <div class="deck-sell-table-wrap">
                  <table class="deck-sell-table">
                    <thead>
                      <tr>
                        <th class="col-pick" />
                        {sortHeader('card', 'Card')}
                        {sortHeader('qty', 'Qty')}
                        {sortHeader('condition', 'Cond')}
                        {sortHeader('language', 'Lang')}
                        {sortHeader('finish', 'Finish')}
                        {sortHeader('unit', cur(), true)}
                        {sortHeader('total', 'Total', true)}
                        <th class="col-act" />
                      </tr>
                    </thead>
                    <tbody>
                      <For each={sortedActiveRows()}>
                        {(row) => {
                          const isListed = () => row.status === 'listed';
                          const isPicked = () => picked().has(row.key);
                          return (
                            <tr class={[sectionToneClass(row.section), { 'is-picked': isPicked(), 'is-listed': isListed(), 'is-invalid': !isListed() && row.pricePkn <= 0 }]} data-morph-card="true">
                              <td class="col-pick">
                                <input
                                  type="checkbox"
                                  disabled={isListed()}
                                  checked={isPicked()}
                                  onChange={() => togglePick(row.key)}
                                  aria-label={`Select ${row.name}`}
                                />
                              </td>
                              <td class="col-card">
                                <div class="deck-sell-tbl-card">
                                  <ThumbZoom src={cardImageSrc(row)} full allowNarrow delayMs={80} alt={row.name || ''} maxHeight={460}>
                                    <span class="deck-sell-tbl-thumb">
                                      <CardArt src={cardImageSrc(row)} alt={row.name} morphKey={String(row.key)} />
                                    </span>
                                  </ThumbZoom>
                                  <div class="deck-sell-tbl-ident" data-morph-text="true">
                                    <strong title={row.name}>{row.name}</strong>
                                    <SellExpansionPick
                                      row={row}
                                      disabled={isListed()}
                                      onPickPrinting={(cand) => applyPrintingPick(row, cand)}
                                    />
                                  </div>
                                </div>
                              </td>
                              <td class="col-qty">
                                <div class="deck-sell-stepper deck-sell-tbl-stepper">
                                  <button
                                    type="button"
                                    disabled={isListed() || row.qty <= 1}
                                    onClick={() => updateRow(row.key, { qty: Math.max(1, row.qty - 1) })}
                                  >
                                    −
                                  </button>
                                  <input
                                    type="number"
                                    min="1"
                                    max="99"
                                    disabled={isListed()}
                                    value={row.qty}
                                    onInput={(e) => updateRow(row.key, {
                                      qty: Math.max(1, Math.min(99, Math.trunc(Number(e.currentTarget.value) || 1))),
                                    })}
                                  />
                                  <button
                                    type="button"
                                    disabled={isListed() || row.qty >= 99}
                                    onClick={() => updateRow(row.key, { qty: Math.min(99, row.qty + 1) })}
                                  >
                                    +
                                  </button>
                                </div>
                              </td>
                              <td class="col-cond">
                                <SellConditionPick
                                  compact
                                  disabled={isListed()}
                                  value={row.condition}
                                  onChange={(val) => updateRow(row.key, { condition: val })}
                                />
                              </td>
                              <td class="col-lang">
                                <SellLangPick
                                  compact
                                  disabled={isListed()}
                                  value={row.language}
                                  onChange={(val) => updateRow(row.key, { language: val })}
                                />
                              </td>
                              <td class="col-fin">
                                <SellFinishPick
                                  compact
                                  disabled={isListed()}
                                  value={row.foilState}
                                  onChange={(val) => updateRow(row.key, { foilState: val })}
                                />
                              </td>
                              <td class="col-unit">
                                <input
                                  class={['deck-sell-tbl-price', { 'is-taken': taken() === row.key }]}
                                  type="text"
                                  inputmode="decimal"
                                  disabled={isListed()}
                                  title="Your price"
                                  aria-label={`Your price for ${row.name}`}
                                  value={pknToInputValue(row.pricePkn, cur())}
                                  onChange={(e) => updateRow(row.key, {
                                    pricePkn: inputValueToPkn(e.currentTarget.value, cur()),
                                    priceTouched: true,
                                  })}
                                />
                                <SellPriceSource row={row} currency={cur()} disabled={isListed()} onUse={(pkn) => usePrice(row.key, pkn)} />
                              </td>
                              <td class="col-tot deck-sell-tbl-total">
                                {row.pricePkn > 0 ? formatSellerPrice(row.qty * row.pricePkn, cur()) : '—'}
                              </td>
                              <td class="col-act">
                                <Show
                                  when={!isListed()}
                                  fallback={<span class="deck-sell-status is-ok">✓</span>}
                                >
                                  <button
                                    type="button"
                                    class="deck-sell-remove"
                                    title="Remove from batch"
                                    onClick={() => updateRow(row.key, { included: false })}
                                  >
                                    ×
                                  </button>
                                </Show>
                              </td>
                            </tr>
                          );
                        }}
                      </For>
                    </tbody>
                  </table>
                </div>
              </Show>

              {/* Removed cards restore strip */}
              <Show when={showRemoved() && removedRows().length > 0}>
                <section class="deck-sell-extra">
                  <h3>Removed from batch ({removedRows().length})</h3>
                  <div class="deck-sell-removed-list">
                    <For each={removedRows()}>
                      {(row) => (
                        <div class="deck-sell-removed-row">
                          <span>{row.qty}× <strong>{row.name}</strong> <span class="muted">{row.set} {row.num}</span></span>
                          <button
                            type="button"
                            class="deck-sell-chip-btn"
                            onClick={() => updateRow(row.key, { included: true })}
                          >
                            + Restore
                          </button>
                        </div>
                      )}
                    </For>
                  </div>
                </section>
              </Show>

              {/* Unmatched cards inline catalog matcher */}
              <Show when={unmatchedRows().length > 0}>
                <section class="deck-sell-extra">
                  <div class="deck-sell-extra-head">
                    <h3>Needs catalog match ({unmatchedRows().length})</h3>
                    <span class="muted">Pick a Pokoin printing to include these cards in your batch.</span>
                  </div>
                  <div class="deck-sell-unmatched-list">
                    <For each={unmatchedRows()}>
                      {(row) => (
                        <div class="deck-sell-unmatched-item">
                          <div class="deck-sell-unmatched-row">
                            <div class="deck-sell-tbl-card">
                              <ThumbZoom src={cardImageSrc(row)} full allowNarrow delayMs={80} alt={row.name || ''} maxHeight={460}>
                                <span class="deck-sell-tbl-thumb">
                                  <CardArt src={cardImageSrc(row)} alt={row.name} />
                                </span>
                              </ThumbZoom>
                              <div>
                                <strong>{row.qty}× {row.name}</strong>
                                <span class="muted">{[row.set, row.num].filter(Boolean).join(' ')}</span>
                              </div>
                            </div>
                            <button
                              type="button"
                              class="btn ghost deck-sell-match-btn"
                              onClick={() => openCatalogMatch(row)}
                            >
                              {matchingKey() === row.key ? 'Close' : 'Match printing'}
                            </button>
                          </div>

                          <Show when={matchingKey() === row.key}>
                            <div class="deck-sell-match-picker">
                              <Show when={!matchLoading()} fallback={<p class="muted">Searching Pokoin catalog…</p>}>
                                <Show
                                  when={matchCandidates().length > 0}
                                  fallback={<p class="muted">No exact-name printings found in Pokoin catalog.</p>}
                                >
                                  <div class="deck-sell-match-grid">
                                    <For each={matchCandidates()}>
                                      {(cand) => (
                                        <button
                                          type="button"
                                          class="deck-sell-match-opt"
                                          onClick={() => pickCatalogMatch(row, cand)}
                                        >
                                          <CardArt src={imageSrc(cand, 'grid') || cand.imageUrl || cand.gridImageUrl} alt={cand.name} />
                                          <span>
                                            <strong>{cand.name}</strong>
                                            <em class="muted">{cand.set} {cand.number}</em>
                                          </span>
                                        </button>
                                      )}
                                    </For>
                                  </div>
                                </Show>
                              </Show>
                            </div>
                          </Show>
                        </div>
                      )}
                    </For>
                  </div>
                </section>
              </Show>

              <Show when={strategyModal()}>
                {(modal) => (
                  <SellStrategyModal
                    mode={modal().mode}
                    strategy={modal().strategy}
                    preset={modal().preset}
                    strategies={allStrategies()}
                    ctx={pricingCtx()}
                    currency={cur()}
                    signedIn={signedIn()}
                    sampleRows={inspectSamples()}
                    onSaveStrategy={saveStrategyFromModal}
                    onSavedStrategy={handleStrategySaved}
                    onCustomizePreset={(preset) => setStrategyModal({
                      mode: 'create',
                      strategy: normalizeStrategy(preset.seed),
                    })}
                    onSwitchToEdit={(strat) => setStrategyModal({ mode: 'edit', strategy: strat })}
                    onApplyStrategy={(strat) => {
                      setStrategyModal(null);
                      void repriceScope(`strategy:${strat.id}`);
                    }}
                    onClose={() => setStrategyModal(null)}
                  />
                )}
              </Show>

              {/* Slim Floating Submit Dock */}
              <div class="deck-sell-dock">
                <div class="deck-sell-dock-meta">
                  <strong>
                    {readyRows().length} {readyRows().length === 1 ? 'listing' : 'listings'} · {totalCopies()} copies
                  </strong>
                  <span class="muted">
                    {totalPkn() > 0 ? `${formatSellerPrice(totalPkn(), cur())} (${formatPkn(totalPkn())})` : 'Enter prices to list'}
                    <Show when={invalidRows().length > 0}>
                      {' · '}
                      <span class="deck-sell-warn">{invalidRows().length} missing price</span>
                    </Show>
                    <Show when={listedCount() > 0}>
                      {' · '}
                      <span class="deck-sell-ok">{listedCount()} listed</span>
                    </Show>
                  </span>
                </div>

                <div class="deck-sell-dock-actions">
                  <Show when={submitting()}>
                    <span class="muted deck-sell-progress">
                      Listing {progress().done} / {progress().total}…
                    </span>
                  </Show>
                  <Show
                    when={signedIn()}
                    fallback={(
                      <a
                        class="btn deck-btn-cart"
                        href={signInHref()}
                        onClick={persistDraftForAuth}
                      >
                        Sign in to list {totalCopies()} cards
                      </a>
                    )}
                  >
                    <button
                      type="button"
                      class="btn deck-btn-cart"
                      disabled={submitting() || readyRows().length === 0}
                      onClick={submitListings}
                    >
                      {submitting()
                        ? `Listing ${progress().done}/${progress().total}…`
                        : `List ${totalCopies()} cards on Pokoin`}
                    </button>
                  </Show>
                </div>
              </div>
              </Show>
            </div>
          );
        }}
      </Show>
    </Show>
  );
}
