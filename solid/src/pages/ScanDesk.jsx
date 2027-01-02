import { createEffect, createMemo, createSignal, flush, For, onCleanup, onSettled, Show, untrack } from 'solid-js';
import { useLocation, useSearchParams } from '@solidjs/router';
import StockNav from '../components/StockNav.jsx';
import { createSmoothNumber } from '../lib/smooth-number.js';
import { useDialogFocusTrap } from '../lib/a11y.js';
import {
  applyPricing,
  fetchCardSales,
  fetchCheapestPricePknMap,
  fetchExactNameCards,
  fetchCardmarketLivePrices,
  fetchPricingStrategies,
  fetchScanPriceComps,
  fetchSellerBoxSlots,
  savePricingGroup,
  savePricingStrategies,
  imageSrc,
} from '@market/api.js';
import { priceCheckItem, priceCheckKey, priceGame } from '@market/inventory-price.js';
import {
  listingBox,
  occupancyForScanBoxes,
  occupiedAbsForScanBoxes,
  stackOccupancy,
} from '@market/inventory-listings.js';
import { fetchScanImage, rememberActiveSession, scanApi, streamUrl } from '@market/scan-api.js';
import {
  applyToAllEdits,
  BATCH_ROW_FIELDS,
  draftArtworkBucket,
  draftLanguageForPick,
  listingLanguageForPrint,
  preferDraftArtwork,
  remapListingLanguage,
  resolveArtworkRemap,
} from '@market/scan-artwork-versions.js';
import {
  applyItems,
  batchCounts,
  batchValue,
  boxSlots,
  candidateList,
  createPatchChain,
  cycleFinish,
  scanFinishOptions,
  DEFAULTS,
  frameEvents,
  nextAttentionIndex,
  nextBoxPositions,
  newSubmitKey,
  nextFreeStackPosition,
  phaseText,
  queueRows,
  rowProblem,
  sessionPhase,
  slotFilledStack,
  slotFilledStackNumber,
  stackOccupancyFromSlots,
  stepCandidate,
  submitLabel,
  typeQuantity,
} from '@market/scan-model.js';
import { formatSellerPrice } from '@market/seller-currency.js';
import { gridMove, parseScanView, readScanView, SCAN_VIEWS, shortcutFor, writeScanView } from '@market/scan-shortcuts.js';
import { facetSignature } from '@market/scan-pricing.js';
import { matchesBatchLookup } from './scan-desk/batch-lookup.js';
import { connectScanStream } from '@market/scan-stream.js';
import { trackJourney } from '@market/ux-journey.js';
import { game, gameIdFromHost } from '@market/game.js';
import { currencyContext, normalizeStrategy,
  strategyComp } from '@market/pricer.js';
import { readGridZoom, writeGridZoom } from '@market/grid-zoom.js';
import { clearScanPokoContext, setScanPokoContext } from '@market/scan-poko-context.js';
import {
  countByConditionGrade,
  isConditionFilterActive,
  matchesConditionFilter,
  normalizeConditionSelection,
} from '@market/condition-filter.js';
import { marketUrl } from '@market/punchouts.js';
import '@market/scan-desk.css';
import ConditionFilter from '../components/ConditionFilter.jsx';
import InventoryTargets from '../components/desk/InventoryTargets.jsx';
import GridZoomControl from '../components/GridZoomControl.jsx';
import { accountProfile, accountSilver } from '../stores/account.js';
import { authUser, getBearer, signedIn } from '../stores/auth.js';
import { registerBandTarget } from '../lib/select-band.js';
import { sellerCurrency } from '../stores/buyer.js';
import { AutoFocusButton, DefaultsBar, HelpOverlay, PerfPanel, QrBlock } from './scan-desk/bars.jsx';
import { BulkEditBar } from './scan-desk/bulk-bar.jsx';
import {
  acceptSuggestion,
  BATCH_FLAGS_KEY,
  batchFlag,
  displaySlots,
  locationSuggestion,
  parseBatchFlags,
  serializeBatchFlags,
  setBatchFlag,
  STACK_SETUP_OFF_ENABLED,
} from './scan-desk/defaults-state.js';
import {
  createTabGeneration,
  nextTabLabel,
  pickRestoredTab,
  readActiveTabId,
  tabCardCount,
  writeActiveTabId,
} from './scan-desk/tabs.js';
import { applyBatchFrame, applyDefaultsResponse, defaultsFailureMessage, FIELD_NAME, rollbackDefaults, stockAnswerIsForBox } from './scan-desk/defaults-write.js';
import {
  defaultsChoiceLabel,
  loadRememberedDefaultsChoice,
  saveRememberedDefaultsChoice,
} from './scan-desk/defaults-choice.js';
import { ManualAddBar, QueueRow, RowCommentModal, RowPhotosModal } from './scan-desk/rows.jsx';
import { QueueGrid } from './scan-desk/grid.jsx';
import { nextPriceRetry, priceKey, releaseUnsettled } from './scan-desk/price-requests.js';
import { selectPriceRows, startPriceRun } from './scan-desk/price-run.js';
import {
  batchPricingWasAsked,
  effectiveRowPricing,
  pricingApplyBodies,
  pricingChoicePatch,
  pricingChoiceValue,
  pricingFailedLine,
  pricingRowReasons,
  pricingSummaryLine,
  rowIsPriced,
  rowOwnPricing,
  rowPricingChip,
  rowPricingPatch,
} from './scan-desk/pricing.js';
import {
  cmProFallbackOptions,
  evaluateStrategyPrice,
  hasDailyCardmarketOffers,
  hasFreshCardmarketOffers,
  needsLiveCardmarketFetch,
  isStrategyPricedRow,
  marketRefForRow,
  previewSelectedTotal,
  resolveRowStrategy,
  rowHoldsStrategyPrice,
  rowStrategyKey,
  shouldSkipStrategyRow,
} from './scan-desk/strategy-price.js';
import {
  normalizeScanSort,
  parseScanSort,
  readScanSort,
  scanSortOptions,
  scanSortValue,
  sortScanRows,
  toggleScanSort,
  writeScanSort,
} from './scan-desk/sort.js';
import { openCardMarketSource } from './scan-desk/market-link.js';
import { createViewMorph } from '../lib/view-morph.js';
import PricerPopup from '../components/pricer/PricerPopup.jsx';
import { PricerProgressBar } from '../components/pricer/PricerProgressBar.jsx';
import { TagIcon } from '../components/pricer/icons.jsx';
import { allowScanPreview, previewScanDesk, SCAN_PREVIEW_BANNER, SCAN_PREVIEW_ERROR } from './scan-desk/preview-fixture.js';
import {
  FIELD_LABEL,
  loadStoppedPositions,
  loadVersionSet,
  perfSink,
  rememberStoppedPositions,
  cachedVersionSet,
  versionSetCache,
} from './scan-desk/version-sets.js';
import { watch } from './scan-desk/watch.js';
import ScanDeskSkeleton from '../components/ScanDeskSkeleton.jsx';
import { RequireSignIn } from './tools/auth-gate.jsx';
import { usePageTitle } from './tools/board.jsx';

/** Cards one market read takes: the server's own cap (`price_check::MAX_ITEMS`). */
const PRICE_CHECK_LIMIT = 100;
/** Backoff delays (ms) when a live strategy price check or bulk save fails transiently. */
const STRATEGY_RETRY_DELAYS = [2000, 4000, 8000, 16000];

/**
 * Scan Connect desk: the phone pairs with a
 * PIN/QR, scans stream into the queue over SSE, and the seller fixes
 * printings, prices and box slots with PowerTools shortcuts before adding the
 * batch to inventory or the collection. Behaviour follows the React desk
 * line by line; `watch` stands in for useEffect with explicit deps.
 */
/**
 * The desk. `preview` (`?scanPreview`, dev / localhost only): fixture state
 * from `previewScanDesk`, every server call refused before it is sent, batch
 * defaults (the Pricing select included) changed locally.
 */
function ScanDeskDesk(props) {
  const location = useLocation();
  const fixture = props.preview ? previewScanDesk() : null;
  if (fixture) {
    // Each row's version set is its own western printing: no catalog request,
    // and nothing to remap to.
    for (const item of fixture.items) versionSetCache.set(item.cardId, fixture.versionSets[item.cardId]);
  }
  const uid = () => authUser()?.uid || accountProfile()?.uid || '';
  // Sellers price the queue in their local currency.
  const priceCurrency = () => sellerCurrency();
  const [booting, setBooting] = createSignal(!props.preview);
  let bootGen = 0;
  /**
   * One number per tab switch. An answer or a stream frame carries the number it
   * was asked for; one that is no longer current is dropped, so a slow Tab 1
   * reply can never paint over Tab 2. The desk has no request cancellation of
   * its own, so this is what keeps the two tabs apart.
   */
  const tabGen = createTabGeneration();
  const [session, setSession] = createSignal(fixture?.session ?? null);
  const [batch, setBatch] = createSignal(fixture?.batch ?? null);
  const [pairing, setPairing] = createSignal(null);
  const [idleDisconnectNote, setIdleDisconnectNote] = createSignal(false);
  const [serverOffset, setServerOffset] = createSignal(0);
  const [rows, setRows] = createSignal(fixture ? applyItems({}, fixture.items) : {});
  const [pending, setPending] = createSignal({});
  const [streamStatus, setStreamStatus] = createSignal('connecting');
  const [error, setError] = createSignal('');
  const [focusId, setFocusId] = createSignal('');
  const [selection, setSelection] = createSignal(new Set());
  /** Rows ticked to price together ("Price selected"); separate from the shift-range selection. */
  const [picked, setPicked] = createSignal(new Set());
  /** The bulk edit bar's one write is on its way. */
  const [bulkBusy, setBulkBusy] = createSignal(false);
  /** How the batch is shown: the table, or a grid of tiles. The seller's last
   * choice lives in this browser; a store that refuses keeps it for this session. */
  const viewStore = typeof localStorage === 'undefined' ? null : localStorage;
  const [view, setView] = createSignal(readScanView(viewStore));
  const morph = createViewMorph();
  const [sort, setSort] = createSignal(readScanSort(viewStore));
  const chooseSort = (next) => setSort(writeScanSort(viewStore, next));
  const toggleColumnSort = (field) => chooseSort(toggleScanSort(effectiveSort(), field));
  /** Multi-condition / range display filter (`[]` = all grades). Never touches storageList. */
  const [conditionFilter, setConditionFilter] = createSignal([]);
  const chooseConditionFilter = (next) => setConditionFilter(normalizeConditionSelection(next));
  const conditionFilterOn = createMemo(() => isConditionFilterActive(conditionFilter()));
  /** Inline batch lookup filter (never touches storageList). */
  const [batchQuery, setBatchQuery] = createSignal('');
  const batchQueryOn = createMemo(() => batchQuery().trim().length > 0);
  const queueFilterOn = createMemo(() => conditionFilterOn() || batchQueryOn());
  const [gridZoom, setGridZoom] = createSignal(readGridZoom());
  const chooseGridZoom = (next) => setGridZoom(writeGridZoom(next));
  const [connectMinimized, setConnectMinimized] = createSignal((() => {
    try { return localStorage.getItem('pokoin.scanConnectMinimized') === '1'; } catch (_) { return false; }
  })());
  const chooseConnectMinimized = (next) => {
    const val = Boolean(next);
    setConnectMinimized(val);
    try { localStorage.setItem('pokoin.scanConnectMinimized', val ? '1' : '0'); } catch (_) { /* private mode */ }
  };
  function chooseView(next) {
    const chosen = parseScanView(next);
    morph.turn(() => setView(chosen));
    writeScanView(viewStore, chosen);
  }
  /** Row ids the pricer pop-up sets a pricing choice for (null: closed). */
  const [pricingFor, setPricingFor] = createSignal(null);
  const [pricingModal, setPricingModal] = createSignal(null);
  const [toasts, setToasts] = createSignal([]);
  const [stackFull, setStackFull] = createSignal(false);
  let stackFullTimer = null;
  const [helpOpen, setHelpOpen] = createSignal(false);
  const [confirmOpen, setConfirmOpen] = createSignal(false);
  const [confirmRemoveAll, setConfirmRemoveAll] = createSignal(false);
  const [removingAll, setRemovingAll] = createSignal(false);
  /** A defaults change held for the seller's choice: `{ patch, stackOff }`. */
  const [pendingDefaults, setPendingDefaults] = createSignal(null);
  const [confirmOverwriteAll, setConfirmOverwriteAll] = createSignal(false);
  /** The scope the seller asked to be remembered (`''`: ask about every change). */
  const [savedDefaultsChoice, setSavedDefaultsChoice] = createSignal(loadRememberedDefaultsChoice());
  /** "Remember this choice" in the modal; off again every time it opens. */
  const [rememberDefaultsChoice, setRememberDefaultsChoice] = createSignal(false);
  const [replaceFor, setReplaceFor] = createSignal('');
  const [photoModalRowId, setPhotoModalRowId] = createSignal('');
  const [commentModalRowId, setCommentModalRowId] = createSignal('');
  /** The stack-setup dialog and the bulk popovers: open means no row hotkey behind them. */
  const [stackSetupOpen, setStackSetupOpen] = createSignal(false);
  const [bulkPopoversOpen, setBulkPopoversOpen] = createSignal(false);
  const [submitting, setSubmitting] = createSignal(false);
  // Reactive CardTrader push progress for large batches (survives switching to a new batch).
  const [ctPush, setCtPush] = createSignal(null);
  let ctPollTimer = 0;
  function stopCtPoll() {
    if (ctPollTimer) {
      window.clearTimeout(ctPollTimer);
      ctPollTimer = 0;
    }
  }
  function trackCardTraderPush(batchId, initialCt, rowsSnapshot) {
    stopCtPoll();
    if (!batchId || !initialCt) return;
    const total = Number(initialCt.total) || Number(initialCt.done) || 0;
    setCtPush({
      batchId,
      pending: Boolean(initialCt.pending),
      ok: initialCt.ok !== false,
      total,
      done: Number(initialCt.done) || 0,
      succeeded: Number(initialCt.succeeded ?? initialCt.productIds?.length ?? 0),
      failed: Number(initialCt.failed ?? initialCt.errors?.length ?? 0),
      errorLine: initialCt.ok === false ? cardtraderRefusalLine(initialCt.errors, rowsSnapshot || list()) : '',
    });
    if (!initialCt.pending) return;
    const poll = async () => {
      try {
        const t = await token();
        const snap = await scanApi.batch(t, batchId);
        const ct = snap?.batch?.submitResult?.cardtrader;
        if (!ct) return;
        const nextTotal = Number(ct.total) || total;
        const nextDone = Number(ct.done) || 0;
        const nextSucceeded = Number(ct.succeeded ?? ct.productIds?.length ?? 0);
        const nextFailed = Number(ct.failed ?? ct.errors?.length ?? 0);
        setCtPush({
          batchId,
          pending: Boolean(ct.pending),
          ok: ct.ok !== false,
          total: nextTotal,
          done: nextDone,
          succeeded: nextSucceeded,
          failed: nextFailed,
          errorLine: ct.ok === false ? cardtraderRefusalLine(ct.errors, rowsSnapshot || snap.items || []) : '',
        });
        if (ct.pending) {
          ctPollTimer = window.setTimeout(poll, 1500);
        }
      } catch (_) {
        ctPollTimer = window.setTimeout(poll, 2500);
      }
    };
    ctPollTimer = window.setTimeout(poll, 1200);
  }
  onCleanup(() => stopCtPoll());
  const [problems, setProblems] = createSignal({});
  /** Finalize intent: list → listings+ownership; collection → ownership only; safe → Trade Safe binder. */
  const [submitIntent, setSubmitIntent] = createSignal('list');
  const isPriceOptionalIntent = (intent = submitIntent()) => intent === 'collection' || intent === 'safe';
  const [openTabs, setOpenTabs] = createSignal([]);
  const [tabBusy, setTabBusy] = createSignal(false);
  const [renamingTabId, setRenamingTabId] = createSignal('');
  const [renameDraft, setRenameDraft] = createSignal('');
  /** `fetchPricingStrategies` answer for the Pricing select (null until loaded). */
  const [pricingData, setPricingData] = createSignal(fixture?.pricing ?? null);
  /** The seller's currency, as the strategies answer states it: for every pricing label. */
  const pricingCtx = () => currencyContext(pricingData()?.pricerSettings, pricingData()?.currencyRate);
  /** One line after submit: what batch pricing did, or that it failed. */
  const [pricingNote, setPricingNote] = createSignal({ text: '', failed: false });
  /** Per row: why the pricing the row named left it without a price (`{ [rowId]: text }`). */
  const [pricingReasons, setPricingReasons] = createSignal(fixture?.pricingReasons ?? {});
  const [now, setNow] = createSignal(Date.now());
  const [images, setImages] = createSignal({});
  // Bumped to re-run the price suggestion effect for a row whose price field was emptied.
  const [priceRetry, setPriceRetry] = createSignal(0);
  // Bumped after a backoff when a live strategy price check fails transiently.
  const [strategyRetry, setStrategyRetry] = createSignal(0);
  const [pricingProgress, setPricingProgress] = createSignal(null);
  const canUseCustomPricing = () => Boolean(props.preview || accountSilver());
  /** PowerTools single-card draft: printing picked, Qty focused, hotkeys edit, Enter creates. */
  const [draft, setDraft] = createSignal(null);
  const [boxStockRows, setBoxStockRows] = createSignal([]);
  const [recentBoxNames, setRecentBoxNames] = createSignal(props.preview ? ['etb-collection', 'megaevoluzionietb', 'box1'] : []);
  /** Batch-defaults switches the batch row has no field for: see defaults-state.js. */
  const [stackOff, setStackOff] = createSignal(false);
  const [locationTouched, setLocationTouched] = createSignal(false);
  let qtyBuffer = { id: '', buffer: '', at: 0 };
  const undoStack = [];
  let redoStack = [];
  let pricesAsked = new Set();
  // Sold comps per printing, and the cheapest listed price per printing, both
  // held for the whole mount: an in-flight read answers for its printing, so a
  // new scan never re-queries what a slow request already covers.
  const slicesCache = new Map();
  const marketCompCache = new Map();
  const marketCompInFlight = new Map();
  const cmPrefetched = new Set();
  const [compVersion, setCompVersion] = createSignal(0);
  const cheapestCache = new Map();
  const cheapestInFlight = new Map();
  // rowId → the shape whose price field the seller typed in (see rowNeedsPrice).
  let priceTouched = new Map();
  let suggestedFor = new Map();
  // `${rowId}:${signature}` → failed lookups or saves so far (see retryPrices).
  let priceFailures = new Map();
  // `${rowId}:${signature}` → ms until which a row that used its retry budget
  // is left alone, so giving up does not turn into a request storm.
  let priceRetryAt = new Map();
  let priceRetryTimer = null;
  let priceRetryIn = 0;
  // rowId → { signature, pkn }: the last default price, restored when the
  // price field is left empty.
  let lastSuggested = new Map();
  // rowId → { signature, key, pkn }: what the live strategy runs last priced the
  // row with. A row that loses its rule gives its price back to the suggestion
  // pipeline instead of keeping another strategy's number.
  let strategyWritten = new Map();
  // rowId → the `${shape}~${rule}` keys whose strategy fetch/save is currently in flight.
  let strategyInFlight = new Map();
  let strategyRetryTimer = null;
  let strategyRetryAttempt = 0;
  let lastStrategyIntent = '';
  /** Everything the claim helpers in `scan-desk/price-requests.js` read. */
  const priceBooks = () => ({
    pricesAsked,
    suggestedFor,
    priceFailures,
    retryAt: priceRetryAt,
    signatureOf: facetSignature,
    now: () => Date.now(),
  });
  const patchChain = createPatchChain();
  const remapTried = new Set();
  let queueEl = null;
  let locationInput = null;
  let stackButton = null;
  /** What the Batch defaults bar can do on command: apply a typed Location now. It reports
   * `null` when the bar leaves the page, so a removed control is never commanded. */
  let defaultsBar = null;
  /** What the bulk bar can do on command: shut its popovers, the same Escape path. */
  let bulkBar = null;
  let draftQtyInput = null;
  let addSearchInput = null;
  let submitKey = newSubmitKey();
  let pendingTargets = { pokoin: true, cardtrader: false };
  // Newest first: follow new scans while the seller is at the top of the queue.
  let followNewest = true;
  let intentionalDisconnect = false;
  let wasPhoneConnected = false;
  let firstScanSeen = false;

  const dispatch = (action) => {
    setRows((state) => (action.type === 'reset' ? applyItems({}, action.items) : applyItems(state, action.items)));
  };

  // ---------------------------------------------------------------- session

  const token = (force = false) => (props.preview ? Promise.reject(new Error(SCAN_PREVIEW_ERROR)) : getBearer(force));

  async function startSession(batchId, { silentBoot = false } = {}) {
    setError('');
    const perf = perfSink();
    // The tab this answer belongs to: a switch taken mid-flight retires it.
    const gen = tabGen.current;
    const t0 = performance.now();
    try {
      const t = await token();
      const tokenMs = Math.round(performance.now() - t0);
      const t1 = performance.now();
      const data = await scanApi.start(t, batchId);
      const startMs = Math.round(performance.now() - t1);
      // A new batch is a new first card.
      firstScanSeen = false;
      trackJourney('scan_started', { type: batchId ? 'batch_resume' : 'new_batch' });
      // Paint the PIN/QR tile before the items snapshot fetch on explicit restarts;
      // initial page boot stays on ScanDeskSkeleton until items + pricing settle.
      setSession(() => data.session);
      setBatch(() => data.batch);
      rememberActiveTab(data.batch?.id);
      setSubmitIntent(readSavedTabIntent(data.batch?.id));
      if (data.batch?.id && data.batch?.status === 'open') {
        setOpenTabs((prev) => (prev.some((row) => row.id === data.batch.id) ? prev : [...prev, data.batch]));
      }
      setPairing(() => data.pairing);
      setServerOffset(Number(data.serverTime) - Date.now());
      if (!silentBoot) flush();
      rememberActiveSession(data.session?.id || '');
      perf.push({ kind: 'desk-start', tokenMs, startMs, pairing: Boolean(data.pairing), at: Date.now() });
      const t2 = performance.now();
      const snapshot = await scanApi.batch(t, data.batch.id);
      if (gen !== tabGen.current) return;
      dispatch({ type: 'reset', items: snapshot.items });
      perf.push({
        kind: 'desk-batch',
        batchMs: Math.round(performance.now() - t2),
        items: (snapshot.items || []).length,
        at: Date.now(),
      });
    } catch (err) {
      // A start retired by a tab switch is not this tab's failure to report.
      if (gen !== tabGen.current) return;
      trackJourney('error_shown', { type: 'scan_start', code: String(err?.code || 'scan_start_failed') });
      setError(err.message || 'Scan could not start.');
      perf.push({ kind: 'desk-start-error', message: err.message || '', at: Date.now() });
    }
  }

  watch(() => [signedIn(), uid()], ([on, id]) => {
    if (props.preview || !on || !id) return;
    // A different account in this tab never sees the previous seller's batch.
    const gen = ++bootGen;
    setBooting(true);
    setSession(null);
    setBatch(null);
    setPairing(null);
    dispatch({ type: 'reset', items: [] });
    (async () => {
      // The open tabs come first: a reload lands back on the tab the seller left,
      // but only while that tab is still open.
      const tabs = await loadOpenTabs();
      const saved = pickRestoredTab(tabs, readActiveTabId(globalThis.localStorage, id));
      if (gen !== bootGen) return;
      await Promise.allSettled([
        startSession(saved || undefined, { silentBoot: true }),
        loadPricing(),
      ]).finally(() => {
        if (gen === bootGen) setBooting(false);
      });
    })();
  });

  async function loadPricing() {
    if (fixture) {
      setPricingData(fixture.pricing);
      return;
    }
    try {
      setPricingData(await fetchPricingStrategies(await token()));
    } catch (_) {
      /* the select still offers "No pricing"; a saved choice shows as not found */
      setPricingData(null);
    }
  }

  function readSavedTabIntent(batchId) {
    if (!batchId) return 'list';
    try {
      const v = globalThis.localStorage?.getItem(`pokoin.scanTabIntent:${batchId}`);
      if (v === 'list' || v === 'collection' || v === 'safe') return v;
    } catch (_) { /* ignore */ }
    return 'list';
  }

  function writeSavedTabIntent(batchId, intent) {
    if (!batchId) return;
    try {
      globalThis.localStorage?.setItem(`pokoin.scanTabIntent:${batchId}`, intent);
    } catch (_) { /* ignore */ }
  }

  function chooseSubmitIntent(next) {
    setSubmitIntent(next);
    const id = untrack(batch)?.id;
    if (id) writeSavedTabIntent(id, next);
  }

  async function loadOpenTabs() {
    if (props.preview) return [];
    try {
      const t = await token();
      const data = await scanApi.openBatches(t);
      const listNow = Array.isArray(data?.batches) ? data.batches : [];
      setOpenTabs(listNow);
      return listNow;
    } catch (_) { /* best-effort */ }
    return [];
  }

  /**
   * The tab a reload comes back to, keyed by seller so two accounts sharing a
   * browser each find their own. Written whenever the desk lands on a batch.
   */
  function rememberActiveTab(batchId) {
    const id = uid();
    if (!id) return;
    writeActiveTabId(globalThis.localStorage, id, batchId || '');
  }

  /**
   * Everything the desk holds about the tab it is leaving: the queue itself is
   * replaced by the new tab's snapshot, but the picks, the filters, the draft,
   * the pricing progress and the error problems belong to the old tab alone and
   * are dropped here, before any answer for the new one can land.
   */
  function resetBatchLocalState() {
    submitKey = newSubmitKey();
    setPricingNote({ text: '', failed: false });
    setPricingReasons({});
    setConfirmOpen(false);
    // The submit in flight belongs to the tab it started on: `submit` retires its
    // own answers on the generation bump and leaves the flag alone, so the tab
    // being switched to is never left disabled by it.
    setSubmitting(false);
    setPendingDefaults(null);
    setConfirmOverwriteAll(false);
    // A bar removed with its dialog open reports false from its own cleanup; this is the
    // desk's own guarantee that the keyboard is free for the batch that follows.
    setStackSetupOpen(false);
    setBulkPopoversOpen(false);
    setPicked(new Set());
    setFocusId('');
    setPending({});
    setProblems({});
    setDraft(null);
    setPricingProgress(null);
    setBoxStockRows([]);
    setBatchQuery('');
    setConditionFilter([]);
    // The CardTrader push banner and its poll belong to the batch just submitted.
    stopCtPoll();
    setCtPush(null);
    undoStack.length = 0;
    redoStack = [];
    pricesAsked = new Set();
    priceTouched = new Map();
    suggestedFor = new Map();
    priceFailures = new Map();
    priceRetryAt = new Map();
    lastSuggested = new Map();
    marketCompCache.clear();
    marketCompInFlight.clear();
    cmPrefetched.clear();
    strategyWritten = new Map();
    strategyInFlight = new Map();
    clearTimeout(strategyRetryTimer);
    strategyRetryTimer = null;
    strategyRetryAttempt = 0;
    lastStrategyIntent = '';
  }

  /**
   * Move the desk to another open tab. The generation is taken before the first
   * await so anything still in flight for the tab being left is retired: its
   * snapshot, its SSE frames and its error cannot land on the tab the seller is
   * switching to. The phone keeps its pairing — the server only repoints the
   * session, so the next scan lands in the new tab without re-pairing.
   */
  async function switchTab(targetBatchId) {
    if (props.preview || !targetBatchId || tabBusy() || targetBatchId === untrack(batch)?.id) return;
    const prevId = untrack(batch)?.id;
    if (prevId) writeSavedTabIntent(prevId, untrack(submitIntent));
    const gen = tabGen.next();
    setTabBusy(true);
    setError('');
    try {
      const t = await token();
      resetBatchLocalState();
      setSubmitIntent(readSavedTabIntent(targetBatchId));
      const curSess = untrack(session);
      if (curSess?.id && (curSess.status === 'connected' || curSess.status === 'waiting')) {
        try {
          const switched = await scanApi.switchSession(t, curSess.id, targetBatchId);
          if (gen !== tabGen.current) return;
          setSession(() => switched.session);
          setBatch(() => switched.batch);
          rememberActiveTab(targetBatchId);
          if (switched.pairing) setPairing(() => switched.pairing);
          if (switched.serverTime) setServerOffset(Number(switched.serverTime) - Date.now());
          const snapshot = await scanApi.batch(t, targetBatchId);
          if (gen !== tabGen.current) return;
          dispatch({ type: 'reset', items: snapshot.items });
          if (snapshot.batch) setBatch((cur) => ({ ...cur, ...snapshot.batch }));
          return;
        } catch (err) {
          // A pairing that lapsed mid-switch is not a failure: startSession
          // resumes this tab and repaints the PIN below.
          if (err?.code !== 'session_ended') throw err;
        }
      }
      await startSession(targetBatchId);
    } catch (err) {
      if (gen === tabGen.current) setError(err?.message || 'Could not switch scan tab.');
    } finally {
      setTabBusy(false);
      void loadOpenTabs();
    }
  }

  async function createNewTab() {
    if (props.preview || tabBusy()) return;
    setTabBusy(true);
    setError('');
    try {
      const t = await token();
      const created = await scanApi.createBatch(t, {
        title: nextTabLabel(untrack(openTabs)),
        defaults: { game: untrack(defaults)?.game || gameIdFromHost() },
      });
      const createdBatch = created?.batch;
      if (!createdBatch?.id) {
        setError('Could not create scan tab.');
        return;
      }
      setOpenTabs((prev) => [...prev, createdBatch]);
      // switchTab owns the busy flag from here, and refuses to run while it is set.
      setTabBusy(false);
      await switchTab(createdBatch.id);
    } catch (err) {
      setError(err?.message || 'Could not create scan tab.');
    } finally {
      setTabBusy(false);
    }
  }

  async function commitRenameTab(tabId) {
    const next = String(untrack(renameDraft) || '').trim();
    setRenamingTabId('');
    if (!tabId || !next) return;
    try {
      const t = await token();
      const res = await scanApi.renameBatch(t, tabId, next);
      const updated = res?.batch;
      if (updated) {
        setOpenTabs((prev) => prev.map((row) => (row.id === tabId ? { ...row, title: updated.title } : row)));
        if (untrack(batch)?.id === tabId) setBatch((cur) => (cur ? { ...cur, title: updated.title } : cur));
      }
    } catch (err) {
      setError(err?.message || 'Could not rename tab.');
    }
  }

  async function closeTab(tab, event) {
    event?.stopPropagation();
    if (props.preview || tabBusy() || !tab?.id) return;
    const isCurrent = tab.id === untrack(batch)?.id;
    const cardCount = tabCardCount(tab, { current: isCurrent, cards: counts().cards });
    if (cardCount > 0 && !globalThis.confirm?.(`Close "${tab.title || 'this tab'}" and discard its ${cardCount} staged card${cardCount === 1 ? '' : 's'}?`)) {
      return;
    }
    setTabBusy(true);
    setError('');
    try {
      const t = await token();
      await scanApi.discard(t, tab.id);
      const remaining = untrack(openTabs).filter((row) => row.id !== tab.id);
      setOpenTabs(remaining);
      // switchTab owns the busy flag from here, and refuses to run while it is set.
      setTabBusy(false);
      if (isCurrent) {
        if (remaining.length > 0) {
          await switchTab(remaining[remaining.length - 1].id);
        } else {
          await newBatch();
        }
      }
    } catch (err) {
      setError(err?.message || 'Could not close tab.');
    } finally {
      setTabBusy(false);
    }
  }

  onSettled(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => {
      clearInterval(timer);
      clearTimeout(priceRetryTimer);
      clearTimeout(strategyRetryTimer);
      clearScanPokoContext();
    };
  });

  // ---------------------------------------------------------------- stream

  watch(() => [batch()?.id], ([batchId]) => {
    if (!batchId || props.preview) return undefined;
    const perf = perfSink();
    // Frames of the tab this stream was opened for. A switch retires the number
    // before the new one exists, so a frame still in the socket when the seller
    // changes tab is dropped instead of painting the old tab's cards.
    const streamGen = tabGen.current;
    const handle = connectScanStream({
      batchId,
      urlFor: (id, cursor) => streamUrl(id, cursor),
      getToken: token,
      onStatus: setStreamStatus,
      onEvent: (name, data) => {
        if (!tabGen.isCurrent(streamGen)) return;
        if (name === 'hello') {
          if (data.session) setSession(() => data.session);
          if (data.batch) setBatch((current) => ({ ...current, ...data.batch }));
          setServerOffset(Number(data.serverTime) - Date.now());
        } else if (name === 'items') {
          const arrivedAt = Date.now();
          const offset = untrack(serverOffset);
          const events = frameEvents(untrack(rows), data.items, { serverNowMs: arrivedAt + offset });
          dispatch({ type: 'items', items: data.items });
          for (const event of events) {
            if (event.type === 'merged') {
              pushToast({ id: event.mergedId, text: `Qty ${event.from} → ${event.to}`, itemId: event.mergedId });
            }
            const item = data.items.find((row) => row.id === (event.id || event.mergedId));
            if (event.type === 'added') {
              // A scan is the seller putting a card in a box: it accepts the
              // box the desk was suggesting, and a box still being typed is
              // applied now, so this card takes the box on screen instead of
              // the one from before.
              void flushLocationDraft();
            }
            if (event.type === 'added' && item) {
              if (!firstScanSeen) {
                firstScanSeen = true;
                trackJourney('scan_first_item', { type: 'scan_connect' });
              }
              console.info('[scan-desk] dashboard-row', {
                itemId: item.id,
                recognitionState: item.recognitionState,
                cardId: item.cardId || null,
                name: item.cardName || item.name || null,
                set: item.setName || null,
                number: item.collectorNumber || null,
                score: item.recognition?.topScore ?? null,
                seq: item.seq,
              });
            }
            if (item?.receivedAt && item?.capturedAt) {
              // All in server-clock ms: capturedAt is the phone capture mapped to server time.
              const arrivedServer = arrivedAt + offset;
              const captured = Date.parse(item.capturedAt);
              const toRequest = item.timings?.captureToRequestMs ?? null;
              const identify = item.timings?.identifyMs ?? null;
              const resultAt = toRequest != null && identify != null ? captured + toRequest + identify : null;
              requestAnimationFrame(() => {
                if (perf.length > 5000) perf.splice(0, perf.length - 5000);
                perf.push({
                  id: item.id,
                  captureToRequestMs: toRequest,
                  identifyMs: identify,
                  resultToDesktopMs: resultAt != null ? Math.max(0, arrivedServer - resultAt) : null,
                  receivedToDesktopMs: Math.max(0, arrivedServer - Date.parse(item.receivedAt)),
                  frameToRenderMs: Date.now() - arrivedAt,
                  captureToRenderMs: Math.max(0, Date.now() + untrack(serverOffset) - captured),
                  at: Date.now(),
                });
              });
            }
            if (event.type === 'added' && followNewest) {
              setFocusId(event.id);
            }
          }
        } else if (name === 'session') {
          const next = data.session;
          if (wasPhoneConnected && next?.status === 'waiting' && !intentionalDisconnect) {
            setIdleDisconnectNote(true);
          }
          if (next?.status === 'connected') {
            if (!wasPhoneConnected) trackJourney('scan_phone_connected', { type: 'scan_connect' });
            setIdleDisconnectNote(false);
            intentionalDisconnect = false;
          }
          wasPhoneConnected = next?.status === 'connected';
          setSession(() => next);
          if (data.serverTime) setServerOffset(Number(data.serverTime) - Date.now());
          if (next?.status === 'waiting') {
            token().then((t) => scanApi.session(t, next.id)).then((res) => {
              if (!tabGen.isCurrent(streamGen)) return;
              setPairing(() => res.pairing);
              if (res.justIdleDisconnected) setIdleDisconnectNote(true);
            }).catch(() => {});
          }
        } else if (name === 'batch') {
          setBatch((current) => applyBatchFrame(current, data.batch));
        }
      },
    });
    return () => handle.stop();
  });

  // ---------------------------------------------------------------- derived

  function mergeRowPatch(base, patch) {
    if (!patch || typeof patch !== 'object') return base;
    const next = { ...base, ...patch };
    if ('stackSize' in patch || 'stack' in patch || 'startPosition' in patch) {
      const snap = { ...(base.defaultsSnapshot || {}) };
      if (patch.stackSize != null) snap.stackSize = patch.stackSize;
      if (patch.stack != null) snap.stack = patch.stack;
      if (patch.startPosition != null) snap.startPosition = patch.startPosition;
      next.defaultsSnapshot = snap;
    }
    return next;
  }

  const displayRows = createMemo(() => {
    const merged = {};
    const waiting = pending();
    for (const [id, row] of Object.entries(rows())) {
      merged[id] = waiting[id]?.length
        ? waiting[id].reduce((acc, p) => mergeRowPatch(acc, p.changes), row)
        : row;
    }
    return merged;
  });
  /** Storage order: the queue as the server wrote it. Box slots and the next
   * free position are allocated in this order, so a display flip cannot move a
   * card to another slot in the box. */
  const storageList = createMemo(() => queueRows(displayRows()));
  const occupiedAbs = createMemo(() => occupiedAbsForScanBoxes(storageList(), boxStockRows()));
  const slots = createMemo(() => boxSlots(storageList(), { occupiedAbs: occupiedAbs() }));
  /** The Loc column suffix: with the stack setup Off every row keeps the plain box name. */
  const rowSlots = createMemo(() => displaySlots(slots(), { off: stackOff() }));
  const occupancy = createMemo(() => occupancyForScanBoxes(storageList(), boxStockRows()));
  /** stack → highest position this batch takes, per box the batch rows name. */
  const batchOccupancy = createMemo(() => {
    const slotsPerBox = new Map();
    const slotMap = slots();
    for (const row of storageList()) {
      const key = listingBox(String(row.location || '').trim()).toLowerCase();
      const slot = slotMap.get(row.id);
      if (!key || !slot) continue;
      if (!slotsPerBox.has(key)) slotsPerBox.set(key, []);
      slotsPerBox.get(key).push(slot);
    }
    return new Map([...slotsPerBox].map(([key, inBox]) => [key, stackOccupancyFromSlots(inBox)]));
  });
  /** The `#` column: each row's number in the storage order, so a row keeps its
   * number when newer cards arrive above it. */
  const rowNumbers = createMemo(() => {
    const numbers = new Map();
    storageList().forEach((row, index) => numbers.set(row.id, index));
    return numbers;
  });
  const defaults = () => batch()?.defaults || DEFAULTS;
  /** Listing, and the row's own pricing choice or the batch's names a group or strategy: an unpriced row is priced on load. */
  const rowPriced = (row) => submitIntent() === 'list' && rowIsPriced(row, defaults());
  const effectiveSort = createMemo(() => normalizeScanSort(sort(), { isCollection: isPriceOptionalIntent() }));
  const sortDropdownOptions = createMemo(() => {
    const isCollection = isPriceOptionalIntent();
    const base = scanSortOptions({ isCollection });
    const currentVal = scanSortValue(effectiveSort(), { isCollection });
    if (base.some((opt) => opt.value === currentVal)) return base;
    const { field, dir } = effectiveSort();
    const names = {
      order: '#',
      card: 'Name',
      collector: 'Collector No.',
      rarity: 'Rarity',
      release: 'Set release',
      set: 'Set / #',
      language: 'Language',
      condition: 'Condition',
      finish: 'Rarity',
      flags: 'Flags',
      location: 'Location',
      quantity: 'Qty',
      price: 'Price',
      diff: '% Diff',
      unpriced: 'Unpriced',
      pricing: 'Pricing rule',
      state: 'State',
    };
    return [...base, { value: currentVal, label: `${names[field] || field} (${dir === 'asc' ? '↑' : '↓'})` }];
  });
  const conditionCounts = createMemo(() => countByConditionGrade(storageList()));
  const filteredStorageList = createMemo(() => {
    const activeConds = conditionFilter();
    const q = batchQuery().trim();
    const base = storageList();
    let out = activeConds.length ? base.filter((row) => matchesConditionFilter(row, activeConds)) : base;
    if (q) {
      const slots = rowSlots();
      const defs = defaults();
      const pData = pricingData();
      const pCtx = pricingCtx();
      out = out.filter((row) => {
        const slot = slots[row.id];
        const slotLabel = slot ? `${slot.stack}-${slot.position} ${slot.stack} ${slot.position}` : '';
        const pricingLabel = rowPricingChip(row, defs, pData, pCtx).label || '';
        return matchesBatchLookup(row, q, { slotLabel, pricingLabel });
      });
    }
    return out;
  });
  /** Display order: condition-filtered & sorted view for Table, Grid, and keyboard navigation. */
  const list = createMemo(() => sortScanRows(filteredStorageList(), effectiveSort(), {
    numbers: rowNumbers(),
    slots: rowSlots(),
    isCollection: isPriceOptionalIntent(),
    problemOf: (row) => problems()[row.id] || row.cardtraderError || rowProblem(row, { intent: submitIntent(), priced: rowPriced }),
    reasonOf: (row) => pricingReasons()[row.id] || '',
    pricingLabelOf: (row) => rowPricingChip(row, defaults(), pricingData(), pricingCtx()).label,
    marketPriceOf: (row) => lastSuggested.get(row.id)?.pkn ?? cheapestCache.get(String(row.cardId || '')) ?? null,
  }));
  const counts = createMemo(() => batchCounts(displayRows(), { intent: submitIntent(), priced: rowPriced }));
  const shownCounts = createMemo(() => batchCounts(displayRows(), { intent: submitIntent(), priced: rowPriced, displayed: true }));
  /** The batch's worth, over the rows with pending patches: a typed price or
   * quantity shows at once. Never PKN — the seller reads their local currency. */
  const value = createMemo(() => batchValue(displayRows()));
  const selectedValue = createMemo(() => {
    const ids = picked();
    if (!ids.size) return { totalPkn: 0, pricedRows: 0, pricedCards: 0, unpricedRows: 0, unpricedCards: 0 };
    const rowsMap = displayRows();
    const subset = {};
    for (const id of ids) {
      if (rowsMap[id]) subset[id] = rowsMap[id];
    }
    return batchValue(subset);
  });
  const smoothBatchPkn = createSmoothNumber(() => value().totalPkn, { duration: 280 });
  const smoothSelectedPkn = createSmoothNumber(() => selectedValue().totalPkn, { duration: 240 });
  const valueLabel = createMemo(() => {
    if (isPriceOptionalIntent() || !(value().totalPkn > 0)) return '';
    return `Batch ${formatSellerPrice(smoothBatchPkn(), priceCurrency())}`;
  });
  const selectedValueLabel = createMemo(() => {
    if (isPriceOptionalIntent() || !picked().size) return '';
    return `Selected (${picked().size}) ${formatSellerPrice(smoothSelectedPkn(), priceCurrency())}`;
  });
  const phaseInfo = createMemo(() => phaseText(sessionPhase(session(), now(), serverOffset()), session()));
  const closed = () => Boolean(batch() && batch().status !== 'open');
  const stockUid = uid;

  // Expose lightweight live Scan Desk UI state so Poko can answer seller questions
  // about the active batch, focused/selected cards, and unpriced items.
  watch(
    () => [batch()?.id, submitIntent(), view(), effectiveSort(), priceCurrency(), focusId(), picked(), pricingReasons()],
    ([batchId, intent, viewMode, activeSort, currency, focusedItemId, pickedSet, reasons]) => {
      if (props.preview || !batchId) {
        clearScanPokoContext();
        return;
      }
      setScanPokoContext({
        batchId,
        intent,
        view: viewMode,
        sort: scanSortValue(activeSort, { isCollection: isPriceOptionalIntent(intent) }),
        currency,
        focusedItemId,
        selectedItemIds: [...pickedSet],
        pricingReasons: reasons,
      });
    },
  );

  // Push Game picker (dashboard localStorage override) into batch defaults for a fresh/empty
  // batch. Never silently overwrite an existing non-empty batch's game just because another tab
  // visited a different TCG.
  watch(() => [batch()?.id, closed()], ([batchId, isClosed]) => {
    if (!batchId || isClosed) return;
    const id = gameIdFromHost();
    const existing = String(defaults().game || '').trim();
    const hasRows = Number(batch()?.rows) > 0 || activeRows().length > 0;
    if (existing && (existing === id || hasRows)) return;
    setDefaults({ game: id });
  });
  const focusIndex = createMemo(() => list().findIndex((row) => row.id === focusId()));
  const focused = () => (focusIndex() >= 0 ? list()[focusIndex()] : null);

  watch(() => [focusId(), list()], ([id, rowsNow]) => {
    // Nothing focused yet: the newest card is at the top of the queue.
    if (!id && rowsNow.length) setFocusId(rowsNow[0].id);
  });

  /** Bring the focused row or tile into view, in whichever queue is on screen. */
  function scrollFocusedIntoView() {
    const id = focusId();
    if (!id || !queueEl) return;
    const el = queueEl.querySelector(`[data-row="${id}"]`);
    el?.scrollIntoView?.({ block: 'nearest' });
  }
  watch(() => [focusId()], () => scrollFocusedIntoView());

  /** The table's div or the grid's: the queue on screen owns scroll and keyboard. */
  function setQueueEl(el) {
    const switched = Boolean(queueEl) && queueEl !== el;
    queueEl = el;
    // Switching view has to bring the card that already has focus back in sight;
    // the first queue of a fresh page must not move the page.
    if (switched) untrack(scrollFocusedIntoView);
  }

  /** What the queue says while it holds nothing. */
  function queueEmptyText() {
    if (queueFilterOn() && storageList().length > 0) {
      if (batchQueryOn() && !conditionFilterOn()) {
        return `No cards match “${batchQuery().trim()}” (${storageList().length} in batch).`;
      }
      if (batchQueryOn() && conditionFilterOn()) {
        return `No cards match “${batchQuery().trim()}” and the selected condition filter (${storageList().length} in batch).`;
      }
      return `No cards match the selected condition filter (${storageList().length} in batch).`;
    }
    return session()?.status === 'connected'
      ? 'Scan a card with your phone, or search above to add one.'
      : 'Search above to add a card, or connect your phone to scan.';
  }

  /** Click or shift-click of a row or a tile: focus it, or widen to a range. */
  function rowFocus(event, id) {
    const rowsNow = list();
    const at = rowsNow.findIndex((r) => r.id === id);
    const anchor = focusId();
    if (event.shiftKey && anchor) {
      const a = rowsNow.findIndex((r) => r.id === anchor);
      const [from, to] = a < at ? [a, at] : [at, a];
      setSelection(new Set(rowsNow.slice(from, to + 1).map((r) => r.id)));
    } else {
      setSelection(new Set());
      setFocusId(id);
    }
    followNewest = at === 0;
  }

  /** The grid's own measure: tiles per row, and how many tiles it draws. */
  let gridApi = null;

  /** Arrow keys in the grid view: a tile sideways, a whole row up or down. */
  function moveGrid(direction) {
    const rowsNow = list();
    if (!rowsNow.length) return;
    const at = gridMove({
      index: focusIndex(),
      count: gridApi ? gridApi.count() : rowsNow.length,
      columns: gridApi ? gridApi.columns() : 1,
      direction,
    });
    if (rowsNow[at]) setFocusId(rowsNow[at].id);
  }

  // The queue is part of the page. Follow new scans only while the seller
  // is already at the top of that page, where the newest card lands.
  onSettled(() => {
    const onScroll = () => {
      if (!queueEl) return;
      const rect = queueEl.getBoundingClientRect();
      followNewest = rect.top < 80;
    };
    window.addEventListener('scroll', onScroll, { passive: true });
    return () => window.removeEventListener('scroll', onScroll);
  });

  // Keep where the seller stopped per box (stack + position) so the next
  // session can resume at the same divider. An empty batch has not placed a
  // card yet: writing its pristine 1·1 here erased the stop before the resume
  // effect below could read it. Explicit Stack/Position edits are remembered
  // in setDefaults.
  watch(
    () => [storageList(), occupiedAbs(), occupancy(), defaults().location, defaults().startPosition, defaults().stack, defaults().stackSize],
    ([rowsNow, occupied, boxesOccupancy, , , , stackSize]) => {
      const size = Math.max(1, Math.trunc(Number(stackSize)) || 1);
      if (!rowsNow.length) return;
      const next = nextBoxPositions(rowsNow, { occupiedAbs: occupied, occupancy: boxesOccupancy });
      const store = loadStoppedPositions();
      let dirty = false;
      for (const [box, cursor] of next) {
        const prev = store[box];
        if (!prev || prev.stack !== cursor.stack || prev.startPosition !== cursor.startPosition) {
          store[box] = {
            stack: cursor.stack,
            startPosition: cursor.startPosition,
            stackSize: cursor.stackSize || size,
          };
          dirty = true;
        }
      }
      if (dirty) rememberStoppedPositions(store);
    },
  );

  // Advance Stack / Position as cards land, and flash when a divider fills.
  // Storage order: the last card in the queue is the one that filled a stack.
  let prevListLen = 0;
  watch(() => [storageList(), occupiedAbs(), occupancy()], ([rowsNow, occupied, boxesOccupancy]) => {
    const d = defaults();
    const loc = String(d.location || '').trim();
    const len = rowsNow.length;
    const grew = len > prevListLen;
    prevListLen = len;
    if (!loc || !grew || !len) return;
    const size = Math.max(1, Math.trunc(Number(d.stackSize)) || 1);
    const slotMap = slots();
    const last = rowsNow[rowsNow.length - 1];
    const slot = last && slotMap.get(last.id);
    // Size 1 = one card per divider: nothing "fills", so never flash/toast.
    if (size > 1 && slot && slotFilledStack(slot)) {
      setStackFull(true);
      if (stackFullTimer) clearTimeout(stackFullTimer);
      stackFullTimer = setTimeout(() => setStackFull(false), 2800);
      pushToast({ text: `Stack ${slotFilledStackNumber(slot)} full — next divider`, ms: 3200 });
    } else if (size === 1 && stackFull()) {
      setStackFull(false);
    }
    const next = nextBoxPositions(rowsNow, { occupiedAbs: occupied, occupancy: boxesOccupancy }).get(loc);
    if (!next) return;
    const patch = {};
    if (next.stack !== (d.stack ?? 1)) patch.stack = next.stack;
    if (next.startPosition !== (d.startPosition ?? 1)) patch.startPosition = next.startPosition;
    if (Object.keys(patch).length) setDefaults(patch);
  });

  // A batch continues after the last card added to the box. That inventory
  // slot wins even when a saved cursor ran ahead into an empty stack.
  let boxStock = { key: '', box: '', rows: [] };
  watch(
    () => [batch()?.id, defaults().location, closed(), stockUid()],
    ([batchId, location, isClosed, sellerUid]) => {
      const loc = String(location || '').trim();
      if (props.preview || isClosed || !batchId || !loc || !sellerUid) return undefined;
      const box = listingBox(loc);
      const key = `${batchId}|${box}`;
      if (boxStock.key === key) return undefined;
      boxStock = { key, box, rows: [] };
      let cancelled = false;
      (async () => {
        try {
          const askedSize = Math.max(1, Math.trunc(Number(defaults().stackSize)) || 1);
          // The server counts every card in the box: all games, paused and inactive too.
          const data = await fetchSellerBoxSlots(sellerUid, await getBearer(), { box, stackSize: askedSize });
          if (cancelled) return;
          const stock = Array.isArray(data?.rows) ? data.rows : [];
          boxStock = { key, box, rows: stock };
          setBoxStockRows(stock);
          const d = defaults();
          if (listingBox(String(d.location || '').trim()) !== box) return;
          const size = Math.max(1, Math.trunc(Number(d.stackSize)) || 1);
          if (size !== askedSize) return;
          const next = data?.next;
          if (!next) return;
          // Inventory is the cursor, including when a saved stop ran ahead of
          // the last card actually added (that stop opened an empty stack). The
          // server names the stack to continue; what that stack holds decides
          // the position, so a partially filled stack is not restarted.
          const wantedSize = Math.max(1, Math.trunc(Number(next.stackSize)) || size);
          const cursor = cursorForBox(box, wantedSize, next.stack, stock);
          if (
            cursor.stack !== (d.stack ?? 1)
            || (wantedSize === 1 ? 1 : cursor.startPosition) !== (d.startPosition ?? 1)
            || next.stackSize !== size
          ) {
            setDefaults({
              stack: Math.min(9999, cursor.stack),
              startPosition: wantedSize === 1 ? 1 : cursor.startPosition,
              ...(next.stackSize !== size ? { stackSize: next.stackSize } : {}),
            });
          }
        } catch (_) {
          boxStock = { key: '', box: '', rows: [] }; // retry on the next location change
          setBoxStockRows([]);
        }
      })();
      return () => { cancelled = true; };
    },
  );

  // An empty location suggests the box on the seller's newest listing. It is a
  // suggestion and nothing else: writing it into the batch defaults is what
  // stamped a box the seller never chose on every card of the batch, and the
  // answer used to land in the field while a box was still being typed. The
  // box list is fetched once per batch, for the menu as well as the suggestion.
  let boxesAsked = '';
  watch(
    () => [batch()?.id, closed(), stockUid()],
    ([batchId, isClosed, sellerUid]) => {
      if (props.preview || isClosed || !batchId || !sellerUid) return undefined;
      if (boxesAsked === batchId) return undefined;
      boxesAsked = batchId;
      let cancelled = false;
      (async () => {
        try {
          const data = await fetchSellerBoxSlots(sellerUid, await getBearer());
          if (cancelled) return;
          setRecentBoxNames((Array.isArray(data?.boxes) ? data.boxes : []).map((entry) => String(entry?.box || '')).filter(Boolean));
        } catch (_) {
          boxesAsked = ''; /* the field stays empty; the seller can still type a box */
        }
      })();
      return () => { cancelled = true; };
    },
  );
  const knownBoxes = createMemo(() => {
    const seen = new Set();
    const out = [];
    const add = (raw) => {
      const box = listingBox(String(raw || '').trim());
      if (!box) return;
      const key = box.toLowerCase();
      if (seen.has(key)) return;
      seen.add(key);
      out.push(box);
    };
    for (const name of recentBoxNames()) add(name);
    for (const row of storageList()) add(row?.location);
    add(defaults().location);
    return out;
  });
  const boxSuggestion = createMemo(() => locationSuggestion({
    boxes: recentBoxNames(),
    location: defaults().location,
    touched: locationTouched(),
  }));

  // The switches the batch row has no column for, kept per batch in this
  // browser so "Off" and "the seller has a hand on Location" survive a reload.
  let batchFlags = parseBatchFlags(localStorage.getItem(BATCH_FLAGS_KEY));
  function rememberBatchFlag(name, value) {
    const batchId = untrack(batch)?.id;
    if (!batchId) return;
    batchFlags = setBatchFlag(batchFlags, batchId, name, value);
    try {
      localStorage.setItem(BATCH_FLAGS_KEY, serializeBatchFlags(batchFlags));
    } catch (_) { /* private mode etc. — the switch stays for this session */ }
  }
  function markLocationTouched() {
    if (locationTouched()) return;
    setLocationTouched(true);
    rememberBatchFlag('locationTouched', true);
  }
  /** Stack setup Off: the gear goes grey and the rows keep the plain box name. */
  function rememberStackOff(next) {
    setStackOff(Boolean(next));
    rememberBatchFlag('stackOff', Boolean(next));
  }
  watch(() => [batch()?.id], ([batchId]) => {
    setConditionFilter([]);
    setLocationTouched(batchFlag(batchFlags, batchId || '', 'locationTouched'));
    // A stored stack-off flag from before the gate must not grey the gear: the
    // choice is not on offer until the server holds an off value.
    setStackOff(STACK_SETUP_OFF_ENABLED && batchFlag(batchFlags, batchId || '', 'stackOff'));
  });

  /**
   * Apply the Location the seller is typing before a row is created with the
   * one from before it: a scan that arrives, or a card added from search.
   */
  function flushLocationDraft() {
    // A closed batch has no defaults to change and no bar left to read from.
    if (closed()) return undefined;
    const accepted = acceptSuggestion({
      suggestion: boxSuggestion(),
      location: untrack(defaults).location,
      touched: locationTouched(),
    });
    if (accepted) return setDefaults(accepted);
    return defaultsBar?.commitLocation();
  }

  /**
   * Where the next card of `box` goes when the cursor is thought to sit at
   * `fromStack`: the stock in the box plus this batch decide whether that
   * stack still has room, so a card never lands on position 1 of a stack that
   * already holds cards. `rows` overrides the fetched stock (the location
   * effect has the answer in hand).
   */
  function cursorForBox(box, stackSize, fromStack, rows = null) {
    const size = Math.max(1, Math.trunc(Number(stackSize)) || 1);
    const stock = rows ?? (boxStock.box === box ? boxStock.rows : []);
    return nextFreeStackPosition(
      [stackOccupancy(stock, box, size), batchOccupancy().get(String(box || '').toLowerCase())],
      size,
      fromStack,
    );
  }

  /** Next stack and position when the seller types a stack: stock plus this batch. */
  function cursorForStack(stack) {
    const d = defaults();
    const loc = String(d.location || '').trim();
    const size = Math.max(1, Math.trunc(Number(d.stackSize)) || 1);
    const wanted = Math.max(1, Math.min(9999, Math.trunc(Number(stack)) || 1));
    if (!loc || size === 1) return { stack: wanted, startPosition: 1 };
    return cursorForBox(listingBox(loc), size, wanted);
  }

  async function resolveBulkBoxCursor(boxName, askedSize) {
    const box = listingBox(String(boxName || '').trim());
    const size = Math.max(1, Math.min(9999, Math.trunc(Number(askedSize)) || 1));
    if (!box) return { stackSize: size, stack: 1, startPosition: 1 };
    const local = cursorForBox(box, size, 1);
    const sellerUid = stockUid();
    if (props.preview || !sellerUid) {
      return { stackSize: size, stack: local.stack, startPosition: size === 1 ? 1 : local.startPosition };
    }
    try {
      const data = await fetchSellerBoxSlots(sellerUid, await getBearer(), { box, stackSize: size });
      const stock = Array.isArray(data?.rows) ? data.rows : [];
      const next = data?.next;
      if (!next) {
        return { stackSize: size, stack: local.stack, startPosition: size === 1 ? 1 : local.startPosition };
      }
      const wantedSize = Math.max(1, Math.trunc(Number(next.stackSize)) || size);
      const cursor = cursorForBox(box, wantedSize, next.stack, stock);
      return {
        stackSize: wantedSize,
        stack: Math.min(9999, cursor.stack),
        startPosition: wantedSize === 1 ? 1 : cursor.startPosition,
      };
    } catch (_) {
      return { stackSize: size, stack: local.stack, startPosition: size === 1 ? 1 : local.startPosition };
    }
  }

  // ---------------------------------------------------------------- toasts / undo

  function pushToast(toast) {
    const id = toast.id || `${Date.now()}-${Math.random()}`;
    setToasts((current) => [...current.filter((t) => t.id !== id), { ...toast, id }].slice(-4));
    setTimeout(() => setToasts((current) => current.filter((t) => t.id !== id)), toast.ms || 6000);
    if (toast.itemId) {
      undoStack.push({ label: toast.text, undo: () => runApi((t) => scanApi.unmerge(t, toast.itemId, batch()?.id)) });
    }
  }

  async function runApi(fn) {
    const t = await token();
    const data = await fn(t);
    if (data?.items) dispatch({ type: 'items', items: data.items });
    return data;
  }

  // An explicit version pick is authoritative: pre-mark the artwork-remap
  // guard so the region-remap effect doesn't bounce the row back to the
  // batch-language sibling on the first click.
  function markPick(row, nextId, nextLang = '') {
    const langs = new Set([remapListingLanguage(row.language, defaults().language)]);
    if (nextLang) langs.add(String(nextLang).trim().toUpperCase());
    for (const lang of langs) {
      const key = `${row.id}\0${lang}\0${String(nextId)}`;
      remapTried.add(key);
      remapTried.add(`${key}\0picked`);
    }
  }

  /**
   * A failed price lookup or save is not "no data": release the rows so the
   * prices effect asks again after a backoff. Never prices them from the
   * "nothing found" fallbacks, and a row that used its budget is asked again
   * later in this same mount rather than left claimed forever.
   */
  function retryPrices(rows, { terminal = false } = {}) {
    const books = priceBooks();
    const { retry, delay } = nextPriceRetry(books, rows, { terminal });
    // A given-up or terminal row is already released by `nextPriceRetry`;
    // `delay` 0 means there is nothing left to ask again for.
    releaseUnsettled(retry, new Set(), books);
    if (!delay) return;
    if (priceRetryTimer && priceRetryIn <= delay) return;
    clearTimeout(priceRetryTimer);
    priceRetryIn = delay;
    priceRetryTimer = setTimeout(() => {
      priceRetryTimer = null;
      priceRetryIn = 0;
      setPriceRetry((n) => n + 1);
    }, delay);
  }

  /** An emptied price field falls back to the default price, never "Needs a price". */
  function restoreDefaultPrice(row) {
    priceTouched.delete(row.id);
    if (row.priceSuggested && row.pricePkn != null) return;
    const signature = facetSignature(row);
    const last = lastSuggested.get(row.id);
    if (last?.signature === signature) {
      patchRows([row.id], { pricePkn: last.pkn, priceSuggested: true }, { label: 'Price' });
      return;
    }
    // No default known for this printing yet: clear the claim *and* the failed
    // attempts and cool-down, or the next ask lands back on a spent budget.
    const key = priceKey(row.id, signature);
    pricesAsked.delete(key);
    suggestedFor.delete(row.id);
    priceFailures.delete(key);
    priceRetryAt.delete(key);
    if (row.pricePkn != null) {
      patchRows([row.id], { pricePkn: null, priceSuggested: false }, { label: 'Price' });
    } else {
      setPriceRetry((n) => n + 1);
    }
  }

  /** True only once the server took every patch: a row is settled on that answer. */
  async function patchRows(ids, changes, { record = true, label = '', printing = null } = {}) {
    // Prefer displayRows (includes in-flight pending) so a version remap right
    // after Batch Defaults → IT does not stomp language back to stale EN.
    const source = untrack(displayRows);
    const committed = untrack(rows);
    const targets = ids.map((id) => source[id] || committed[id]).filter((row) => row && row.status === 'active');
    if (!targets.length) return false;
    const tokenId = `${Date.now()}-${Math.random()}`;
    const optimistic = { ...changes };
    delete optimistic.confirm;
    if (changes.confirm) optimistic.reviewed = true;
    if (changes.cardId) {
      const nextId = String(changes.cardId);
      const pickedGame = String(changes.game || printing?.game || '').trim();
      const rowGame = pickedGame || priceGame(targets[0], gameIdFromHost());
      if (pickedGame && !Object.prototype.hasOwnProperty.call(changes, 'game')) {
        changes.game = pickedGame;
      }
      const cand = candidateList(targets[0]).find((c) => c.cardId === nextId);
      const cached = cachedVersionSet(nextId, rowGame);
      const fromVersions = cached
        ? cached.printings.find((p) => String(p.id || p.card_id) === nextId)
        : null;
      const picked = printing || fromVersions || cand || null;
      const sameCard = nextId === String(targets[0].cardId || '');
      const nationality = String(
        picked?.nationality
          || fromVersions?.nationality
          || cand?.nationality
          || (sameCard ? targets[0].nationality : '')
          || '',
      ).toLowerCase();
      const batchLang = untrack(defaults).language || 'EN';
      const preferredLang = changes.language || targets[0].language || batchLang;
      const nextLang = listingLanguageForPrint(nationality, preferredLang, batchLang);
      Object.assign(optimistic, {
        cardName: picked?.name || fromVersions?.name || cand?.name || targets[0].cardName || '',
        setName: picked?.set_name || picked?.setName || picked?.set
          || fromVersions?.set_name || fromVersions?.setName || fromVersions?.set
          || cand?.setName || '',
        collectorNumber: picked?.card_number
          || picked?.collector_number
          || picked?.collectorNumber
          || picked?.number
          || fromVersions?.card_number
          || fromVersions?.collector_number
          || fromVersions?.collectorNumber
          || fromVersions?.number
          || cand?.number
          || '',
        nationality,
        imageUrl: picked?.image_url || picked?.imageUrl || picked?.image
          || fromVersions?.image_url || fromVersions?.imageUrl
          || targets[0].imageUrl || '',
        // After a version/printing pick, align listing lang to the new print region.
        // Language-only edits keep the chosen code — expansion remaps separately.
        language: nextLang,
        reviewed: true,
        ...(pickedGame ? { defaultsSnapshot: { ...(targets[0].defaultsSnapshot || {}), game: pickedGame } } : {}),
      });
      if (!Object.prototype.hasOwnProperty.call(changes, 'language')) {
        changes.language = optimistic.language;
      }
      markPick(targets[0], nextId, optimistic.language);
    }
    setPending((current) => {
      const next = { ...current };
      for (const row of targets) next[row.id] = [...(next[row.id] || []), { token: tokenId, changes: optimistic }];
      return next;
    });
    if (record) {
      const before = targets.map((row) => [row.id, Object.fromEntries(Object.keys(changes).filter((k) => k !== 'confirm').map((k) => [
        k,
        k === 'stackSize' || k === 'stack' || k === 'startPosition'
          ? Math.max(1, Math.trunc(Number(row.defaultsSnapshot?.[k])) || 1)
          : row[k],
      ]))]);
      undoStack.push({
        label: label || 'Edit',
        undo: () => Promise.all(before.map(([id, prev]) => (Object.keys(prev).length ? patchRows([id], prev, { record: false }) : null))),
        redo: () => patchRows(ids, changes, { record: false }),
      });
      redoStack = [];
    }
    try {
      if (props.preview) {
        // The preview edits its fixture rows on the page.
        const live = untrack(rows);
        const { confirm: _confirm, ...fields } = changes;
        dispatch({
          type: 'items',
          items: targets.map((row) => {
            const base = live[row.id] || row;
            return { ...mergeRowPatch(base, { ...optimistic, ...fields }), seq: Number(base.seq || 0) + 1 };
          }),
        });
        return;
      }
      // Serialize per row: the version-switch patch (which clears the stale
      // price) must land before the follow-up price suggestion is sent, or the
      // server applies them out of order and wipes the fresh suggestion.
      await Promise.all(targets.map((row) => patchChain(
        row.id,
        () => runApi((t) => scanApi.patch(t, row.id, changes, batch()?.id)),
      )));
      return true;
    } catch (err) {
      setError(err.message || 'Change not saved.');
      return false;
    } finally {
      setPending((current) => {
        const next = { ...current };
        for (const row of targets) {
          next[row.id] = (next[row.id] || []).filter((p) => p.token !== tokenId);
          if (!next[row.id].length) delete next[row.id];
        }
        return next;
      });
    }
  }

  // Quantity is never a batch default: each scan is one card. Older batches
  // saved another Qty — reset it so the phone stops stamping it on every
  // capture.
  watch(() => [batch()?.id, batch()?.defaults?.quantity, closed()], ([batchId, quantity, isClosed]) => {
    if (!batchId || isClosed) return;
    if ((Math.trunc(Number(quantity)) || 1) !== 1) setDefaults({ quantity: 1 });
  });

  /**
   * Change a batch default. What the seller chose paints at once — a select
   * that only answers after the previous write looks like a default that
   * cannot be switched — and the write itself goes through one chain per batch,
   * so two quick changes never answer out of order. A field the cards already
   * in the batch carry is the seller's call, so it is held and asked about.
   */
  async function setDefaults(patch, { stackOff: nextStackOff = null } = {}) {
    const current = untrack(batch);
    if (!current?.id) return;
    if (defaultsHoldNeeded(patch)) {
      // A scope the seller already asked to be remembered skips the question.
      const remembered = untrack(savedDefaultsChoice);
      if (remembered === 'new_only') {
        await applyDefaults(patch, nextStackOff);
        return;
      }
      if (remembered === 'all') {
        if (await applyDefaults(patch, nextStackOff)) await applyDefaultsToAll(patch);
        return;
      }
      setConfirmOverwriteAll(false);
      setRememberDefaultsChoice(false);
      setPendingDefaults({ patch, stackOff: nextStackOff });
      return;
    }
    await applyDefaults(patch, nextStackOff);
  }

  /** Whether a patch has to be asked about first: a field in `DEFAULTS_HOLD_FIELDS`, and cards to ask about. */
  function defaultsHoldNeeded(patch) {
    if (!Object.keys(patch || {}).some((key) => DEFAULTS_HOLD_FIELDS.includes(key))) return false;
    return activeRows().length > 0;
  }

  const activeRows = () => untrack(storageList).filter((row) => row.status === 'active');

  /** Paint the choice and send it: no card already in the batch is touched by it. */
  async function applyDefaults(patch, nextStackOff = null) {
    const current = untrack(batch);
    if (!current?.id) return;
    if (nextStackOff !== null) rememberStackOff(nextStackOff);
    const before = { ...(current.defaults || {}) };
    setBatch((prev) => ({ ...prev, defaults: { ...prev.defaults, ...patch } }));
    await patchChain(`defaults:${current.id}`, () => saveDefaults(patch, before));
  }

  /** The serialised half: the stock hint of a typed box, the request, its answer. */
  async function saveDefaults(patch, before) {
    const current = untrack(batch);
    if (!current?.id) return;
    const d = untrack(defaults);
    const sellerUid = untrack(stockUid);
    let nextPatch = { ...patch };
    // Typing a box after cards were scanned empty: look at live stock in that
    // box and resume stack/position after the last taken slot before rows get
    // the bare location (otherwise every row anchors at ·1 and collides).
    if (Object.prototype.hasOwnProperty.call(patch, 'location') && sellerUid) {
      const loc = String(patch.location || '').trim();
      if (loc) {
        const box = listingBox(loc);
        const size = Math.max(1, Math.trunc(Number(patch.stackSize ?? d.stackSize)) || 1);
        const key = `${current.id}|${box}`;
        const asked = { batchId: current.id, box, key };
        try {
          const data = await fetchSellerBoxSlots(sellerUid, await getBearer(), { box, stackSize: size });
          // Another box was typed while this was in flight (its optimistic
          // value is already on screen): the desk computes every slot out of
          // one `boxStock`, so this answer may not move it any more.
          const now = {
            batchId: untrack(batch)?.id,
            box: listingBox(String(untrack(defaults).location || '').trim()),
            key: boxStock.key,
          };
          if (stockAnswerIsForBox(asked, now)) {
            const stock = Array.isArray(data?.rows) ? data.rows : [];
            boxStock = { key, box, rows: stock };
            setBoxStockRows(stock);
            setRecentBoxNames((Array.isArray(data?.boxes) ? data.boxes : []).map((entry) => String(entry?.box || '')).filter(Boolean));
            const next = data?.next;
            if (next && patch.stack == null && patch.startPosition == null) {
              const wantedSize = Math.max(1, Math.trunc(Number(next.stackSize)) || size);
              const cursor = cursorForBox(box, wantedSize, next.stack, stock);
              nextPatch = {
                ...nextPatch,
                stack: Math.min(9999, cursor.stack),
                startPosition: wantedSize === 1 ? 1 : cursor.startPosition,
                ...(next.stackSize !== size ? { stackSize: next.stackSize } : {}),
              };
            }
          }
        } catch (_) {
          /* stock hint is best-effort; submit still seeds from inventory */
        }
      } else {
        setBoxStockRows([]);
        boxStock = { key: '', box: '', rows: [] };
      }
    }
    const merged = { ...untrack(defaults), ...nextPatch };
    const loc = String(merged.location || '').trim();
    if (loc && (nextPatch.startPosition != null || nextPatch.stack != null || nextPatch.stackSize != null)) {
      const size = Math.max(1, Math.trunc(Number(nextPatch.stackSize ?? d.stackSize)) || 1);
      const store = loadStoppedPositions();
      store[loc] = {
        stack: Math.max(1, Math.trunc(Number(nextPatch.stack ?? d.stack)) || 1),
        startPosition: size === 1 ? 1 : Math.max(1, Math.trunc(Number(nextPatch.startPosition ?? d.startPosition)) || 1),
        stackSize: size,
      };
      rememberStoppedPositions(store);
    }
    setBatch((prev) => ({ ...prev, defaults: { ...prev.defaults, ...nextPatch } }));
    try {
      // The preview keeps its defaults on the page only.
      if (props.preview) return true;
      const t = await token();
      const data = await scanApi.defaults(t, current.id, nextPatch);
      // Only the keys this write set, and never an answer older than the
      // newest default applied: the batch view is a whole snapshot of the
      // moment the server took it, not of what the desk has since chosen.
      setBatch((prev) => applyDefaultsResponse(prev, { patch: nextPatch, view: data?.batch }));
      return true;
    } catch (err) {
      // A default the server never took must not stay on screen: the next scan
      // takes the defaults in force on the server, not the ones shown here.
      setBatch((prev) => rollbackDefaults(prev, before, nextPatch));
      setError(`${err.message || 'Defaults not saved.'} ${defaultsFailureMessage(nextPatch)}`);
      return false;
    }
  }

  /** "Apply to newly added cards only": the default, and no card in the batch moves. */
  async function chooseDefaultsNewOnly() {
    const held = untrack(pendingDefaults);
    rememberDefaultsChoiceNow('new_only');
    setConfirmOverwriteAll(false);
    setPendingDefaults(null);
    if (!held) return;
    await applyDefaults(held.patch, held.stackOff);
  }

  /**
   * "Apply to all cards in this batch": the new cards first, then one bulk
   * write over the cards that do not already carry the value. The whole write
   * is one undo entry, so the seller gets their 90 minutes back in one step.
   */
  async function chooseDefaultsAll() {
    const held = untrack(pendingDefaults);
    rememberDefaultsChoiceNow('all');
    setConfirmOverwriteAll(false);
    setPendingDefaults(null);
    if (!held) return;
    if (await applyDefaults(held.patch, held.stackOff)) {
      await applyDefaultsToAll(held.patch);
    }
  }

  /** Store the scope the seller ticked "Remember this choice" for. */
  function rememberDefaultsChoiceNow(choice) {
    if (!untrack(rememberDefaultsChoice)) return;
    saveRememberedDefaultsChoice(choice);
    setSavedDefaultsChoice(choice);
  }

  /** One click on the pill forgets the remembered scope: the desk asks again. */
  function clearRememberedDefaultsChoice() {
    saveRememberedDefaultsChoice('');
    setSavedDefaultsChoice('');
  }

  /** The "all cards" half of a defaults change: the bulk write and its undo. */
  async function applyDefaultsToAll(patch) {
    const { edits, undo } = applyToAllEdits(activeRows(), patch);
    if (!edits.length) return;
    if (props.preview) {
      undoStack.push({
        label: 'Batch defaults',
        undo: () => applyRowsOnPage(undo),
        redo: () => applyRowsOnPage(edits),
      });
      applyRowsOnPage(edits);
      return;
    }
    try {
      await bulkEdit(edits);
      undoStack.push({ label: 'Batch defaults', rows: { undo, redo: edits } });
      redoStack = [];
    } catch (err) {
      setError(err.message || 'Cards not changed.');
    }
  }

  /**
   * "Submit current batch & start new": the batch goes out exactly as it is —
   * no row and no default of it changes before the submit answer — and the
   * defaults the seller asked for belong to the batch that follows.
   */
  async function chooseDefaultsSubmitAndNew() {
    const held = untrack(pendingDefaults);
    if (!held) return;
    await submit(pendingTargets);
    if (error() || !closed()) {
      setPendingDefaults(null);
      // The batch that follows never opened: the box stays the one it had.
      defaultsBar?.restoreLocation();
      return;
    }
    setPendingDefaults(null);
    await newBatch();
    await sendDefaultsToNewBatch(held.patch);
  }

  /** The batch that follows takes the defaults the seller asked for. */
  async function sendDefaultsToNewBatch(patch) {
    const fresh = untrack(batch);
    if (!fresh?.id) return;
    const before = { ...(fresh.defaults || {}) };
    setBatch((prev) => ({ ...prev, defaults: { ...prev.defaults, ...patch } }));
    try {
      const t = await token();
      const data = await scanApi.defaults(t, fresh.id, patch);
      setBatch((prev) => applyDefaultsResponse(prev, { patch, view: data?.batch }));
    } catch (err) {
      setBatch((prev) => rollbackDefaults(prev, before, patch));
      setError(`${err.message || 'Defaults not saved.'} ${defaultsFailureMessage(patch)}`);
    }
  }

  /** Cancel: nothing is sent, and the bar shows the defaults the batch still has. */
  function cancelDefaults() {
    setConfirmOverwriteAll(false);
    setPendingDefaults(null);
    defaultsBar?.restoreLocation();
  }

  /** "You have N cards in your current batch": the cards, counted by quantity. */
  const heldCardCount = () => list()
    .filter((row) => row.status === 'active')
    .reduce((sum, row) => sum + (Number(row.quantity) || 0), 0);

  /** Every field the held patch changes, as "Language: EN → IT". */
  const heldChanges = (patch = {}) => {
    const before = batch()?.defaults || {};
    return Object.keys(patch)
      .filter((key) => FIELD_NAME[key] && before[key] !== patch[key])
      .map((key) => `${FIELD_NAME[key]}: ${defaultsValueText(before[key])} → ${defaultsValueText(patch[key])}`);
  };

  /** The card fields the held patch names, by the name the bar gives them. */
  const heldFieldNames = (patch = {}) => Object.keys(patch)
    .filter((key) => BATCH_ROW_FIELDS.includes(key) && FIELD_NAME[key])
    .map((key) => FIELD_NAME[key]);

  function defaultsValueText(value) {
    if (value == null || value === '') return '—';
    if (typeof value === 'boolean') return value ? 'On' : 'Off';
    return String(value);
  }

  /** The preview has no server: the rows on the page take the edits themselves. */
  function applyRowsOnPage(edits) {
    const live = untrack(rows);
    const items = [];
    for (const edit of edits) {
      const base = live[edit.itemId];
      if (!base) continue;
      items.push({ ...mergeRowPatch(base, edit.patch), seq: Number(base.seq || 0) + 1 });
    }
    if (items.length) dispatch({ type: 'items', items });
  }

  async function undo() {
    const entry = undoStack.pop();
    if (!entry) return;
    try {
      await runEntry(entry, 'undo');
      if (entry.redo || entry.rows?.redo) redoStack.push(entry);
    } catch (err) {
      setError(err.message || 'Undo failed.');
    }
  }

  async function redo() {
    const entry = redoStack.pop();
    if (!entry) return;
    await runEntry(entry, 'redo');
    undoStack.push(entry);
  }

  /**
   * One entry, one request. An entry that names several rows (`rows`) moves
   * every one of them in a single bulk action; an entry recorded per row keeps
   * the request it was recorded with.
   */
  async function runEntry(entry, direction) {
    const edits = entry.rows?.[direction];
    if (edits) return edits.length ? bulkEdit(edits) : undefined;
    const run = entry[direction];
    return run ? run() : undefined;
  }

  /** Every named row in one request: the server answers with the rows it wrote. */
  async function bulkEdit(edits) {
    return runApi((t) => scanApi.bulkPatch(t, untrack(batch)?.id, edits));
  }

  /**
   * The bulk edit bar's one write: the edits go out in a single request, the
   * rows the answer names go through the desk's normal `items` dispatch, and the
   * whole change is one undo entry. The selection stays: the seller picks the
   * next value from the same cards.
   *
   * The new values are held on the rows while the request is up — the same
   * `pending` a typed edit uses — so the price run re-reads a row with the facets
   * it is about to land on and drops its in-flight suggestion instead of writing
   * an old shape's price onto a card the seller just reconditioned
   * (`scan-desk/price-run.js`, `staleSuggestion`). A refused write takes the hold
   * back, so nothing but the answer ever reaches the screen.
   */
  async function applyBulkEdits({ edits, undo } = {}) {
    if (!untrack(batch)?.id || !edits?.length) return false;
    if (props.preview) {
      undoStack.push({
        label: 'Bulk edit',
        undo: () => applyRowsOnPage(undo),
        redo: () => applyRowsOnPage(edits),
      });
      redoStack = [];
      applyRowsOnPage(edits);
      return true;
    }
    const holdToken = `${Date.now()}-${Math.random()}`;
    const ids = edits.map((edit) => edit.itemId);
    setBulkBusy(true);
    setPending((state) => {
      const next = { ...state };
      for (const edit of edits) next[edit.itemId] = [...(next[edit.itemId] || []), { token: holdToken, changes: edit.patch }];
      return next;
    });
    try {
      await bulkEdit(edits);
      undoStack.push({ label: 'Bulk edit', rows: { undo, redo: edits } });
      redoStack = [];
      return true;
    } catch (err) {
      setError(err.message || 'Cards not changed.');
      return false;
    } finally {
      setPending((state) => {
        const next = { ...state };
        for (const id of ids) {
          next[id] = (next[id] || []).filter((held) => held.token !== holdToken);
          if (!next[id].length) delete next[id];
        }
        return next;
      });
      setBulkBusy(false);
    }
  }

  // ---------------------------------------------------------------- row commands

  const targetIds = () => {
    const picked = selection();
    if (picked.size) return [...picked];
    const row = focused();
    return row ? [row.id] : [];
  };

  let pickAnchor = '';
  function togglePicked(id, opts = {}) {
    const key = String(id || '');
    if (!key) return;
    if (opts?.shift && pickAnchor) {
      const ids = list().map((row) => String(row.id));
      const from = ids.indexOf(pickAnchor);
      const to = ids.indexOf(key);
      if (from >= 0 && to >= 0) {
        const [lo, hi] = from < to ? [from, to] : [to, from];
        setPicked((current) => {
          const next = new Set(current);
          for (let idx = lo; idx <= hi; idx += 1) next.add(ids[idx]);
          return next;
        });
        pickAnchor = key;
        return;
      }
    }
    setPicked((current) => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
    pickAnchor = key;
  }

  createEffect(
    () => !closed(),
    (open) => {
      if (!open) return undefined;
      return registerBandTarget({
        selector: '.scan-tile[data-row], .scan-row[data-row]',
        attr: 'data-row',
        getSelected: () => picked(),
        setSelected: (next) => setPicked(next),
      });
    },
  );

  /** The pricer pop-up's marked tile: the rows' shared own choice, else none marked. */
  const pricingCurrent = createMemo(() => {
    const ids = pricingFor();
    if (!ids?.length) return null;
    // With in-flight edits: a choice just made marks its tile at once.
    const live = displayRows();
    const keys = new Set(ids.map((id) => JSON.stringify(rowOwnPricing(live[id]))));
    if (keys.size !== 1) return null;
    const own = rowOwnPricing(live[ids[0]]);
    if (!own) return { kind: 'batch' };
    if (own.none) return { kind: 'none' };
    return own.groupId ? { kind: 'group', id: own.groupId } : { kind: 'strategy', id: own.strategyId };
  });

  /** "Batch default" tile: the batch's choice by name. */
  const batchPricingLabel = () => {
    if (!pricingChoiceValue(defaults())) return 'No pricing';
    return rowPricingChip({}, defaults(), pricingData(), pricingCtx()).label;
  };

  function cachedCompForRow(row, defaultGame) {
    if (!row?.cardId) return null;
    const g = priceGame(row, defaultGame || untrack(defaults).game || gameIdFromHost());
    return marketCompCache.get(`${g}:${priceCheckKey(row)}`) || null;
  }

  function priceFallbackForRow(row) {
    if (!row?.cardId || Number(row.pricePkn) > 0) return null;
    compVersion();
    const strategy = resolveRowStrategy(row, defaults(), pricingData());
    if (!strategy) return null;
    const comp = cachedCompForRow(row, defaults().game || gameIdFromHost());
    return cmProFallbackOptions(row, comp, strategy);
  }

  function applyPriceFallback(rowId, pricePkn) {
    if (!(Number(pricePkn) > 0)) return;
    const live = untrack(displayRows)[rowId] || untrack(rows)[rowId];
    if (!live) return;
    priceTouched.set(rowId, facetSignature(live));
    writeStrategyNote(rowId, '');
    patchRows([rowId], { pricePkn: Math.round(Number(pricePkn)), priceSuggested: false }, { label: 'Fallback price' });
  }

  function previewSelectedForStrategy(ids, strategy) {
    if (!ids?.length || !strategy) return null;
    // Subscribe to compVersion so totals update live as background prefetches land.
    compVersion();
    const live = displayRows();
    const selectedRows = ids.map((id) => live[id]).filter(Boolean);
    const defaultGame = defaults().game || gameIdFromHost();
    const summary = previewSelectedTotal(selectedRows, strategy, (row) => {
      const g = priceGame(row, defaultGame);
      const cacheKey = `${g}:${priceCheckKey(row)}`;
      if (!marketCompCache.has(cacheKey)) return undefined;
      return marketCompCache.get(cacheKey);
    });
    if (!summary.totalRows) return null;
    if (summary.pricedRows === 0) {
      return summary.pendingRows > 0
        ? { text: '…', muted: true, note: '' }
        : { text: 'No price', muted: true, note: '' };
    }
    const text = formatSellerPrice(summary.totalPkn, priceCurrency());
    let note = '';
    if (summary.pendingRows > 0) {
      note = `(+${summary.pendingRows} loading…)`;
    } else if (summary.unpricedRows > 0) {
      note = `(${summary.pricedRows}/${summary.totalRows} priced)`;
    }
    return { text, muted: false, note };
  }

  /**
   * Instant (<1ms) strategy evaluation when the row's unified comp is already
   * cached in browser RAM: returns the combined price patch + bookkeeping so
   * `choosePricing` paints the new price in the same frame and persists
   * `{ pricing, pricePkn, priceSuggested }` in one single request instead of
   * waiting on a 3-hop network waterfall.
   */
  function computeInstantStrategyPatch(row, nextPricing, liveDefaults, liveData) {
    if (!untrack(canUseCustomPricing) || !isStrategyPricedRow(row)) return null;
    const synthetic = { ...row, pricing: nextPricing };
    const strategy = resolveRowStrategy(synthetic, liveDefaults, liveData);
    if (!strategy) return null;
    const comp = cachedCompForRow(row, liveDefaults.game || gameIdFromHost());
    if (!comp) return null;
    const rowGame = priceGame(row, liveDefaults.game || gameIdFromHost());
    if (needsLiveCardmarketFetch(comp, strategy) && !cmPrefetched.has(`${rowGame}:${row.cardId}`)) {
      // Cold Cardmarket card not in DB dump yet: let priceStrategyRows trigger live CM fetch.
      return null;
    }
    const res = evaluateStrategyPrice(synthetic, comp, strategy);
    const nextPkn = res.ok ? res.pricePkn : null;
    return {
      pricePatch: { pricePkn: nextPkn, priceSuggested: res.ok },
      written: {
        signature: facetSignature(row),
        key: rowStrategyKey(synthetic, liveDefaults, liveData),
        pkn: nextPkn,
      },
      reason: res.ok ? '' : res.reason,
    };
  }

  function choosePricing(choice) {
    const ids = pricingFor() || [];
    setPricingFor(null);
    setPicked(new Set());
    if (!ids.length) return;
    const nextPricing = rowPricingPatch(choice);
    const live = untrack(displayRows);
    const committed = untrack(rows);
    const liveDefaults = untrack(defaults);
    const liveData = untrack(pricingData);
    if (ids.length === 1) {
      const row = live[ids[0]] || committed[ids[0]];
      const instant = row ? computeInstantStrategyPatch(row, nextPricing, liveDefaults, liveData) : null;
      const patch = instant ? { pricing: nextPricing, ...instant.pricePatch } : { pricing: nextPricing };
      if (instant) {
        strategyWritten.set(row.id, instant.written);
        writeStrategyNote(row.id, instant.reason);
      }
      patchRows(ids, patch, { label: 'Pricing' });
      return;
    }
    const edits = [];
    const undo = [];
    for (const id of ids) {
      const row = live[id] || committed[id];
      if (!row || row.status !== 'active') continue;
      const instant = computeInstantStrategyPatch(row, nextPricing, liveDefaults, liveData);
      const rowPatch = instant ? { pricing: nextPricing, ...instant.pricePatch } : { pricing: nextPricing };
      const undoPatch = instant
        ? { pricing: row.pricing ?? null, pricePkn: row.pricePkn ?? null, priceSuggested: row.priceSuggested ?? false }
        : { pricing: row.pricing ?? null };
      if (instant) {
        strategyWritten.set(row.id, instant.written);
        writeStrategyNote(row.id, instant.reason);
      }
      edits.push({ itemId: row.id, patch: rowPatch });
      undo.push({ itemId: row.id, patch: undoPatch });
    }
    if (edits.length) void applyBulkEdits({ edits, undo });
  }

  /** "New strategy…" in the pop-up: the strategy exists, the Pricing choices list it. */
  async function createPricingStrategy(draft) {
    const strategy = normalizeStrategy(draft);
    if (fixture) {
      const id = strategy.id || `preview-strategy-${Date.now().toString(36)}`;
      setPricingData((current) => {
        const list = current?.strategies || [];
        const exists = list.some((entry) => String(entry.id) === String(id));
        return {
          ...current,
          strategies: exists
            ? list.map((entry) => (String(entry.id) === String(id) ? { ...entry, ...strategy, id } : entry))
            : [...list, { ...strategy, id, groupNames: [] }],
        };
      });
      return id;
    }
    const data = await savePricingStrategies({ strategy }, await token());
    await loadPricing();
    return data.savedId || strategy.id;
  }

  /** "New group…" in the pop-up: the group exists, the Pricing choices list it. */
  async function createPricingGroup(input) {
    if (fixture) {
      const id = input.id || `preview-group-${Date.now().toString(36)}`;
      setPricingData((current) => {
        const list = current?.groups || [];
        const exists = list.some((entry) => String(entry.id) === String(id));
        return {
          ...current,
          groups: exists
            ? list.map((entry) => (String(entry.id) === String(id) ? { ...entry, ...input, id } : entry))
            : [...list, { id, ...input, listingCount: 0, lastAppliedAt: null, lastApplied: null }],
        };
      });
      return id;
    }
    const data = await savePricingGroup({ group: input }, await token());
    await loadPricing();
    return data.groupId;
  }

  function move(delta) {
    const rowsNow = list();
    if (!rowsNow.length) return;
    const index = focusIndex();
    const next = Math.max(0, Math.min(rowsNow.length - 1, (index < 0 ? 0 : index) + delta));
    followNewest = next === 0;
    setFocusId(rowsNow[next].id);
    setSelection(new Set());
  }

  async function removeRows(ids) {
    if (!ids.length) return;
    try {
      for (let i = 0; i < ids.length; i += 8) {
        const chunk = ids.slice(i, i + 8);
        await Promise.all(chunk.map((id) => runApi((t) => scanApi.remove(t, id, batch()?.id))));
      }
    } catch (err) {
      setError(err.message || 'Row not removed.');
      return;
    }
    undoStack.push({
      label: 'Remove',
      undo: () => Promise.all(ids.map((id) => runApi((t) => scanApi.restore(t, id, batch()?.id)))),
      redo: () => removeRows(ids),
    });
    pushToast({
      text: `${ids.length} removed`,
      action: 'Undo',
      run: () => Promise.all(ids.map((id) => runApi((t) => scanApi.restore(t, id, batch()?.id)))),
    });
  }

  async function removeAllVisible() {
    const ids = list().map((row) => row.id);
    if (!ids.length || removingAll()) {
      setConfirmRemoveAll(false);
      return;
    }
    setRemovingAll(true);
    try {
      await removeRows(ids);
      setPicked(new Set());
      setSelection(new Set());
      setConfirmRemoveAll(false);
    } finally {
      setRemovingAll(false);
    }
  }

  async function duplicate(row) {
    let data;
    try {
      data = await runApi((t) => scanApi.duplicate(t, row.id, batch()?.id));
    } catch (err) {
      setError(err.message || 'Row not copied.');
      return;
    }
    const copy = data?.items?.[0];
    if (copy) {
      setFocusId(copy.id);
      undoStack.push({ label: 'Copy', undo: () => runApi((t) => scanApi.remove(t, copy.id, batch()?.id)) });
    }
  }

  const focusAddSearch = () => requestAnimationFrame(() => addSearchInput?.focus());
  const focusDraftQty = () => {
    draftQtyInput?.focus();
    draftQtyInput?.select();
  };

  /** PowerTools single-card: pick a printing → draft with Batch Defaults; Qty autofocus. */
  function startDraft(card) {
    if (!card?.id || closed()) return;
    const d = defaults();
    // The printing the user picked is never swapped; the language follows it.
    const language = draftLanguageForPick(card, d.language);
    setDraft({
      cardId: card.id,
      game: card.game || game().id,
      name: card.name || '',
      set: card.set || '',
      number: card.number || '',
      image: card.image || '',
      language,
      condition: d.condition,
      foilState: d.foilState,
      firstEdition: d.firstEdition,
      signed: d.signed,
      altered: d.altered,
      location: d.location,
      quantity: 1,
    });
  }

  /** JP/KO/ID/TH/VI → japanese|korean; ZH/ZHT → chinese; western langs → western. */
  async function remapDraftArtwork(fromCardId, language, cardName = '') {
    if ((untrack(draft)?.game || game().id) !== 'pokemon') return;
    if (!draftArtworkBucket(language)) return;
    const data = await loadVersionSet(fromCardId);
    const clip = data?.printings || [];
    let preferred = preferDraftArtwork(clip, fromCardId, language);
    if (!preferred) {
      const name = String(cardName || untrack(draft)?.name || '').trim();
      if (name) {
        const nameRows = await fetchExactNameCards(name).catch(() => []);
        preferred = resolveArtworkRemap({
          clipPrintings: clip,
          namePrintings: nameRows,
          currentId: fromCardId,
          listingLanguage: language,
        });
      }
    }
    if (!preferred) return;
    const nextId = String(preferred.id || preferred.card_id || '');
    if (!nextId || nextId === String(fromCardId)) return;
    setDraft((current) => {
      if (!current) return null;
      if (String(current.language || '').toUpperCase() !== String(language || '').toUpperCase()) return current;
      if (String(current.cardId) !== String(fromCardId) && String(current.cardId) !== nextId) return current;
      return {
        ...current,
        cardId: nextId,
        name: preferred.name || current.name,
        set: preferred.set_name || preferred.setName || preferred.set || current.set,
        number: preferred.card_number || preferred.collector_number || preferred.number || current.number,
        image: imageSrc({ ...preferred, id: nextId }, 'grid') || current.image,
      };
    });
  }

  watch(() => [draft()?.cardId], () => {
    if (!untrack(draft)) return undefined;
    const id = requestAnimationFrame(focusDraftQty);
    return () => cancelAnimationFrame(id);
  });

  async function commitDraft({ keep = false } = {}) {
    const current = draft();
    const b = batch();
    if (!current || !b?.id || closed()) return;
    const qty = Math.max(1, Math.min(99, Number(current.quantity) || 1));
    // A box typed in Batch defaults while this draft sat open is the box the
    // seller means: it is applied before the row is created, and the draft has
    // no location control of its own, so the row takes the batch default.
    await flushLocationDraft();
    try {
      const t = await token();
      const data = await scanApi.add(t, b.id, {
        cardId: current.cardId,
        game: current.game || game().id,
        cardName: current.name || '',
        setName: current.set || '',
        collectorNumber: current.number || '',
        imageUrl: current.image || '',
        language: current.language,
        condition: current.condition,
        foilState: current.foilState,
        firstEdition: current.firstEdition,
        signed: current.signed,
        altered: current.altered,
        location: String(untrack(defaults).location || ''),
        quantity: qty,
      });
      const item = data?.items?.[0];
      if (item) markPick({ ...item, language: current.language }, current.cardId);
      if (data?.items) dispatch({ type: 'items', items: data.items });
      if (item) {
        followNewest = true;
        setFocusId(item.id);
        undoStack.push({ label: 'Add', undo: () => runApi((t) => scanApi.remove(t, item.id, batch()?.id)) });
        redoStack = [];
      }
      if (keep) {
        // Create & copy (PT `c`): stay on the same printing for another identity.
        setDraft((prev) => (prev ? { ...prev, quantity: 1 } : null));
        requestAnimationFrame(focusDraftQty);
      } else {
        setDraft(null);
        focusAddSearch();
      }
    } catch (err) {
      setError(err.message || 'Could not add card.');
    }
  }

  function applyAttribute(cmd) {
    const d = defaults();
    if (cmd.target === 'defaults') {
      if (cmd.command === 'set') return setDefaults({ [cmd.field]: cmd.value });
      if (cmd.command === 'toggle') {
        if (cmd.field === 'reverse') {
          const finishes = scanFinishOptions(d.game || gameIdFromHost());
          const foil = finishes.some((entry) => entry.value === 'foil') ? 'foil' : 'reverse';
          return setDefaults({ foilState: d.foilState === foil ? 'standard' : foil });
        }
        return setDefaults({ [cmd.field]: !d[cmd.field] });
      }
      if (cmd.command === 'cycleFinish') return setDefaults({ foilState: cycleFinish(d.foilState, 1, scanFinishOptions(d.game || gameIdFromHost())) });
      return null;
    }
    if (cmd.target === 'draft') {
      const current = draft();
      if (!current) return null;
      if (cmd.command === 'set') {
        setDraft((prev) => (prev ? { ...prev, [cmd.field]: cmd.value } : null));
        if (cmd.field === 'language' && current.cardId) {
          void remapDraftArtwork(current.cardId, cmd.value, current.name || '');
        }
        return null;
      }
      if (cmd.command === 'toggle') {
        if (cmd.field === 'reverse') {
          const finishes = scanFinishOptions(current.game || defaults().game || gameIdFromHost());
          const foil = finishes.some((entry) => entry.value === 'foil') ? 'foil' : 'reverse';
          setDraft((prev) => (prev ? { ...prev, foilState: prev.foilState === foil ? 'standard' : foil } : null));
          return null;
        }
        setDraft((prev) => (prev ? { ...prev, [cmd.field]: !prev[cmd.field] } : null));
        return null;
      }
      if (cmd.command === 'cycleFinish') {
        setDraft((prev) => (prev ? { ...prev, foilState: cycleFinish(prev.foilState, 1, scanFinishOptions(prev.game || defaults().game || gameIdFromHost())) } : null));
        return null;
      }
      return null;
    }
    const ids = targetIds();
    const row = focused();
    if (!ids.length || !row) return null;
    if (cmd.command === 'set') return patchRows(ids, { [cmd.field]: cmd.value }, { label: cmd.value });
    if (cmd.command === 'toggle') {
      if (cmd.field === 'reverse') {
        const finishes = scanFinishOptions(row.game || defaults().game || gameIdFromHost());
        const foil = finishes.some((entry) => entry.value === 'foil') ? 'foil' : 'reverse';
        return patchRows(ids, { foilState: row.foilState === foil ? 'standard' : foil }, { label: foil === 'foil' ? 'Foil' : 'Reverse' });
      }
      return patchRows(ids, { [cmd.field]: !row[cmd.field] }, { label: FIELD_LABEL[cmd.field] });
    }
    if (cmd.command === 'cycleFinish') return patchRows(ids, { foilState: cycleFinish(row.foilState, 1, scanFinishOptions(row.game || defaults().game || gameIdFromHost())) }, { label: 'Rarity' });
    return null;
  }

  function confirmFocused() {
    const row = focused();
    if (!row) return;
    const intent = submitIntent();
    const problem = rowProblem(row, { intent, priced: rowPriced });
    if ((row.recognitionState === 'ambiguous' || row.recognitionState === 'unmatched') && !row.reviewed && row.cardId) {
      patchRows([row.id], { confirm: true }, { label: 'Confirm' });
    } else if (problem === 'no_printing') {
      setReplaceFor(row.id);
      return;
    }
    const rowsNow = list();
    const index = focusIndex();
    const nextIndex = nextAttentionIndex(
      rowsNow.map((item) => (item.id === row.id ? { ...item, reviewed: true } : item)),
      index,
      { intent },
    );
    if (nextIndex >= 0 && nextIndex !== index) setFocusId(rowsNow[nextIndex].id);
    else move(1);
  }

  function quantityDigit(digit) {
    const row = focused();
    if (!row) return;
    const buf = qtyBuffer;
    const fresh = buf.id !== row.id || Date.now() - buf.at > 1200;
    const typed = typeQuantity(fresh ? '' : buf.buffer, digit);
    qtyBuffer = { id: row.id, buffer: typed.buffer, at: Date.now() };
    if (typed.quantity) patchRows(targetIds(), { quantity: typed.quantity }, { label: `Qty ${typed.quantity}` });
  }

  function handleCommand(cmd) {
    const isClosed = closed();
    const row = focused();
    const current = draft();
    switch (cmd.command) {
      case 'cancel':
        if (pendingDefaults()) cancelDefaults();
        else if (confirmRemoveAll()) setConfirmRemoveAll(false);
        else if (confirmOpen()) setConfirmOpen(false);
        else if (photoModalRowId()) setPhotoModalRowId('');
        else if (commentModalRowId()) setCommentModalRowId('');
        else if (replaceFor()) setReplaceFor('');
        else if (stackSetupOpen()) defaultsBar?.closeStackSetup?.();
        else if (bulkPopoversOpen()) bulkBar?.closePopovers?.();
        else if (helpOpen()) setHelpOpen(false);
        else if (current) {
          setDraft(null);
          focusAddSearch();
        } else {
          // Nothing was open to close. Escape only hands the keyboard back to the
          // queue: it must not clear the selection, drop the qty buffer or blur
          // a field the seller is typing in (P0-WEB-3).
          const active = document.activeElement;
          const insideQueue = Boolean(queueEl) && active && queueEl.contains(active);
          if (!insideQueue) {
            if (active && active !== document.body) active.blur?.();
            queueEl?.focus();
          }
        }
        return;
      case 'help':
        setHelpOpen((open) => !open);
        return;
      case 'move':
        if (current) return;
        move(cmd.delta);
        return;
      case 'gridMove':
        if (current) return;
        moveGrid(cmd.direction);
        return;
      case 'nextAttention': {
        const i = nextAttentionIndex(list(), focusIndex(), { intent: submitIntent(), priced: rowPriced });
        if (i >= 0) setFocusId(list()[i].id);
        return;
      }
      case 'set':
      case 'toggle':
      case 'cycleFinish':
        if (!isClosed) applyAttribute(cmd);
        return;
      case 'confirm':
        if (current) {
          commitDraft({ keep: false });
          return;
        }
        if (!isClosed) confirmFocused();
        return;
      case 'duplicate':
        if (current) {
          commitDraft({ keep: true });
          return;
        }
        if (!isClosed && row) duplicate(row);
        return;
      case 'remove':
        if (!isClosed && targetIds().length) removeRows(targetIds());
        return;
      case 'candidate': {
        if (isClosed || !row || current) return;
        const next = stepCandidate(row, cmd.delta);
        if (next) { markPick(row, next); patchRows([row.id], { cardId: next }, { label: 'Printing' }); }
        return;
      }
      case 'pickCandidate': {
        if (isClosed || !row || current) return;
        const cand = candidateList(row)[cmd.index];
        if (cand) { markPick(row, cand.cardId); patchRows([row.id], { cardId: cand.cardId }, { label: 'Printing' }); }
        return;
      }
      case 'qtyDigit':
        if (!isClosed && !current) quantityDigit(cmd.digit);
        return;
      case 'qtyStep':
        if (current) {
          const q = Math.max(1, Math.min(99, Number(current.quantity || 1) + cmd.delta));
          setDraft((prev) => (prev ? { ...prev, quantity: q } : null));
          return;
        }
        if (!isClosed && row) {
          const q = Math.max(1, Math.min(99, Number(row.quantity) + cmd.delta));
          patchRows(targetIds(), { quantity: q }, { label: `Qty ${q}` });
        }
        return;
      case 'qtyBackspace': {
        if (current) return;
        const buf = qtyBuffer;
        if (row && buf.id === row.id && buf.buffer.length > 1) {
          const next = buf.buffer.slice(0, -1);
          qtyBuffer = { ...buf, buffer: next, at: Date.now() };
          patchRows([row.id], { quantity: Number(next) });
        }
        return;
      }
      case 'replace':
        if (!isClosed && row && !current) setReplaceFor(row.id);
        return;
      case 'focusDefault':
        if (cmd.field === 'location') locationInput?.focus();
        else {
          // Alt Q opens the stack setup (cards per stack) behind the gear.
          stackButton?.focus();
          stackButton?.click();
        }
        return;
      case 'pause':
        togglePause();
        return;
      case 'undo':
        undo();
        return;
      case 'redo':
        redo();
        return;
      case 'submit':
        if (!isClosed && counts().ready) submit(pendingTargets);
        return;
      default:
    }
  }

  onSettled(() => {
    function onKey(event) {
      // A picker owns its popup: Enter, Space and the letter keys inside a language
      // toggle, a print toggle or any open listbox are that menu's, never the
      // focused queue row's.
      if (event.target?.closest?.('.lang-toggle, .print-lang-toggle, [role="listbox"]')) return;
      // The confirm dialog's button has focus, so Enter there is a native click.
      const cmd = shortcutFor(event, {
        helpOpen: helpOpen(),
        modalOpen: confirmOpen() || confirmRemoveAll() || Boolean(pendingDefaults()) || Boolean(replaceFor()) || Boolean(pricingFor()) || Boolean(pricingModal()) || Boolean(photoModalRowId()) || Boolean(commentModalRowId()) || stackSetupOpen() || bulkPopoversOpen(),
        draftActive: Boolean(draft()),
        gridView: view() === 'grid',
      });
      if (!cmd) return;
      event.preventDefault();
      handleCommand(cmd);
    }
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  // ---------------------------------------------------------------- prices + images

  /**
   * Live latest-day CardTrader active-market comps for a batch of Scan desk
   * rows of one TCG, cached per (game, facet-key) for the mount so repeated
   * scans of the same printing shape reuse one API round trip.
   */
  /**
   * Unified ScanDesk comp loader (`GET /api/scan-price-comps`): one cached
   * payload per `(game, card-facet)` feeds `Suggested`, every live pricing
   * strategy (CardTrader Pro/Zero/All, Cardmarket Offers/Guide, Pokoin, TCG),
   * modal price previews, and background scan prefetching. Concurrent callers
   * for the same facet share one in-flight promise.
   */
  async function loadMarketPrices(groupRows, rowGame, { force = false } = {}) {
    const g = priceGame({ game: rowGame }, untrack(defaults).game || gameIdFromHost());
    const prices = {};
    const pendingPromises = [];
    const missing = [];
    const seen = new Set();
    const wantKeys = [];
    for (const row of groupRows) {
      const itemKey = priceCheckKey(row);
      const cacheKey = `${g}:${itemKey}`;
      wantKeys.push({ itemKey, cacheKey });
      if (!force && marketCompCache.has(cacheKey)) {
        const cached = marketCompCache.get(cacheKey);
        if (cached) prices[itemKey] = cached;
        continue;
      }
      if (!force && marketCompInFlight.has(cacheKey)) {
        pendingPromises.push(marketCompInFlight.get(cacheKey));
        continue;
      }
      if (seen.has(itemKey)) continue;
      seen.add(itemKey);
      missing.push({ itemKey, cacheKey, item: priceCheckItem(row) });
    }
    if (missing.length) {
      let ok = true;
      const batchPromise = (async () => {
        try {
          const bearer = await token();
          for (let at = 0; at < missing.length; at += PRICE_CHECK_LIMIT) {
            const chunk = missing.slice(at, at + PRICE_CHECK_LIMIT);
            const answer = await fetchScanPriceComps(chunk.map((entry) => entry.item), bearer, { game: g });
            if (!answer?.prices || typeof answer.prices !== 'object') {
              ok = false;
              return;
            }
            for (const entry of chunk) {
              const comp = answer.prices[entry.itemKey] || answer.prices[String(entry.item.cardId)] || null;
              marketCompCache.set(entry.cacheKey, comp);
              if (comp) prices[entry.itemKey] = comp;
            }
          }
          setCompVersion((n) => n + 1);
        } catch (_) {
          ok = false;
        } finally {
          for (const entry of missing) {
            if (marketCompInFlight.get(entry.cacheKey) === batchPromise) {
              marketCompInFlight.delete(entry.cacheKey);
            }
          }
        }
      })();
      for (const entry of missing) marketCompInFlight.set(entry.cacheKey, batchPromise);
      pendingPromises.push(batchPromise);
      await Promise.all(pendingPromises);
      if (!ok) return { ok: false, prices: null };
    } else if (pendingPromises.length) {
      await Promise.all(pendingPromises);
    }
    for (const { itemKey, cacheKey } of wantKeys) {
      if (!prices[itemKey] && marketCompCache.has(cacheKey)) {
        const cached = marketCompCache.get(cacheKey);
        if (cached) prices[itemKey] = cached;
      }
    }
    return { ok: true, prices };
  }

  /**
   * Background prefetch for every active card in the batch (on initial load
   * and as each card is scanned): warms `marketCompCache` immediately so
   * opening the Price modal and switching strategies takes ~1ms, and for ALL
   * signed-in users (normal users, testers, and Silver sellers) enqueues cold
   * cards missing today's daily Cardmarket observation through the load-balanced
   * hub fleet (`mode: 'prefetch'` for non-blocking background warming, or
   * `mode: 'live'` when a Silver Cardmarket offers strategy needs a missing card).
   */
  const prefetchIntent = createMemo(() => {
    const defGame = defaults().game || gameIdFromHost() || 'pokemon';
    return storageList()
      .filter((row) => row.status === 'active' && row.cardId)
      .map((row) => `${priceGame(row, defGame)}:${priceCheckKey(row)}`)
      .join(';');
  });

  watch(
    () => [prefetchIntent(), canUseCustomPricing(), pricingData(), closed(), submitIntent(), batch()?.id],
    ([, silverOn, data, isClosed, intent]) => {
      if (props.preview || isClosed || isPriceOptionalIntent(intent)) return undefined;
      const rowsNow = untrack(storageList).filter((row) => row.status === 'active' && row.cardId);
      if (!rowsNow.length) return undefined;
      const defGame = String(untrack(defaults).game || gameIdFromHost() || 'pokemon');
      const byGame = new Map();
      for (const row of rowsNow) {
        const g = priceGame(row, defGame);
        const itemKey = priceCheckKey(row);
        const cacheKey = `${g}:${itemKey}`;
        if (marketCompCache.has(cacheKey) || marketCompInFlight.has(cacheKey)) continue;
        if (!byGame.has(g)) byGame.set(g, []);
        byGame.get(g).push(row);
      }
      const hasCmOffersStrategy = Boolean(
        silverOn && Array.isArray(data?.strategies)
        && data.strategies.some((s) => normalizeStrategy(s).source === 'cardmarketoffers'),
      );
      void (async () => {
        for (const [g, gRows] of byGame.entries()) {
          await loadMarketPrices(gRows, g);
        }
        if (untrack(closed)) return;
        const liveByGame = new Map();
        const prefetchByGame = new Map();
        for (const row of untrack(storageList)) {
          if (row.status !== 'active' || !row.cardId) continue;
          const g = priceGame(row, defGame);
          const itemKey = priceCheckKey(row);
          const cacheKey = `${g}:${itemKey}`;
          const cardKey = `${g}:${row.cardId}`;
          if (cmPrefetched.has(cardKey)) continue;
          const comp = marketCompCache.get(cacheKey);
          if (!comp) continue;
          if (hasDailyCardmarketOffers(comp)) {
            cmPrefetched.add(cardKey);
            continue;
          }
          cmPrefetched.add(cardKey);
          const targetMap = hasCmOffersStrategy && !hasFreshCardmarketOffers(comp)
            ? liveByGame
            : prefetchByGame;
          if (!targetMap.has(g)) targetMap.set(g, []);
          targetMap.get(g).push(row);
        }
        for (const [g, coldRows] of liveByGame.entries()) {
          for (let i = 0; i < coldRows.length; i += 5) {
            if (untrack(closed)) return;
            const chunk = coldRows.slice(i, i + 5);
            try {
              const liveRes = await fetchCardmarketLivePrices(
                chunk.map((r) => ({ ...priceCheckItem(r), game: g })),
                await token(),
                { game: g, mode: 'live' },
              );
              await loadMarketPrices(chunk, g, { force: true });
              if (liveRes?.challenge) return;
            } catch (_) {
              break;
            }
          }
        }
        for (const [g, coldRows] of prefetchByGame.entries()) {
          for (let i = 0; i < coldRows.length; i += 20) {
            if (untrack(closed)) return;
            const chunk = coldRows.slice(i, i + 20);
            try {
              const res = await fetchCardmarketLivePrices(
                chunk.map((r) => ({ ...priceCheckItem(r), game: g })),
                await token(),
                { game: g, mode: 'prefetch' },
              );
              const warmed = (res?.queued?.length || 0) + (res?.inFlight?.length || 0);
              if (warmed > 0) {
                setTimeout(() => {
                  if (!untrack(closed)) void loadMarketPrices(chunk, g, { force: true });
                }, 8000);
              }
            } catch (_) {
              break;
            }
          }
        }
      })();
      return undefined;
    },
  );

  /**
   * Sold comps for one printing, once for the mount: the promise itself is
   * cached so every row of that printing shares the request, and a read that
   * failed is dropped instead of being kept as "no comps".
   */
  function loadPriceSlices(cardId, row) {
    const id = String(cardId);
    const g = priceGame(row, untrack(defaults).game || gameIdFromHost());
    const key = `${g}:${id}`;
    const cached = slicesCache.get(key);
    if (cached) return cached;
    const pendingSlices = fetchCardSales(id, { slices: true, game: g })
      .then((data) => ({ ok: true, slices: Array.isArray(data?.slices) ? data.slices : [] }))
      .catch(() => {
        if (slicesCache.get(key) === pendingSlices) slicesCache.delete(key);
        return { ok: false, slices: [] };
      });
    slicesCache.set(key, pendingSlices);
    return pendingSlices;
  }

  /**
   * The cheapest listed price of each printing that has no sold comps, asked
   * once per (game, printing) for the mount: a printing another request is still working
   * on is waited for, not queried again. A failed query leaves its printings out
   * of the answer uncached — the run then prices those rows from the documented
   * fallback, so one dead printing neither strands the others nor is remembered
   * as "nobody lists it".
   */
  async function loadCheapestPrices(cardIds, rowGame) {
    const g = priceGame({ game: rowGame }, untrack(defaults).game || gameIdFromHost());
    const want = [...new Set(cardIds.map(String))];
    const cacheKey = (id) => `${g}:${id}`;
    const missing = want.filter((id) => !cheapestCache.has(cacheKey(id)));
    const fresh = missing.filter((id) => !cheapestInFlight.has(cacheKey(id)));
    if (fresh.length) {
      const request = fetchCheapestPricePknMap(fresh, { strict: true, game: g })
        .then((prices) => {
          for (const id of fresh) {
            const value = Number(prices?.[id]);
            const k = cacheKey(id);
            cheapestCache.set(k, value > 0 ? value : null);
            cheapestInFlight.delete(k);
          }
        })
        .catch(() => {
          for (const id of fresh) {
            const k = cacheKey(id);
            if (cheapestInFlight.get(k) === request) cheapestInFlight.delete(k);
          }
        });
      for (const id of fresh) cheapestInFlight.set(cacheKey(id), request);
    }
    await Promise.all(missing.map((id) => cheapestInFlight.get(cacheKey(id))).filter(Boolean));
    const byId = {};
    for (const id of want) {
      const value = cheapestCache.get(cacheKey(id));
      if (value != null) byId[id] = value;
    }
    return byId;
  }

  /**
   * The queue as the price pipeline sees it: which rows exist, what shape each
   * has, whether it holds a price and which shapes the seller took over, plus
   * what the batch wants priced. Location, stack, qty and a price that merely
   * landed are not in here, so they cannot restart the run.
   */
  const priceIntent = createMemo(() => [
    storageList().map((row) => `${row.id} ${facetSignature(row)} ${row.pricePkn == null ? 'none' : row.priceSuggested ? 'suggested' : 'manual'}`).join(';'),
    [...priceTouched].map(([id, signature]) => `${id} ${signature}`).join(';'),
    pricingChoiceValue(defaults()),
  ].join('|'));

  watch(() => [priceIntent(), closed(), submitIntent(), priceRetry(), batch()?.id], ([, isClosed, intent]) => {
    // The preview's unpriced rows stay unpriced: they show "on load".
    if (props.preview || isClosed || isPriceOptionalIntent(intent)) return undefined;
    const picked = untrack(defaults);
    const books = priceBooks();
    // Only the rows no rule owns. A row whose batch or own choice names a group
    // or a strategy is priced from that rule (see the live strategy run below),
    // and a row set to `None` is priced by nothing.
    const open = untrack(storageList).filter((row) => (
      effectiveRowPricing(row, picked) == null && !rowOwnPricing(row)?.none
    ));
    const want = selectPriceRows(open, { books, touched: priceTouched });
    if (!want.length) return undefined;
    // One row at a time, and nothing here cancels a run that is under way: each
    // run re-reads its own rows before it writes (scan-desk/price-run.js).
    void startPriceRun(want, {
      books,
      liveRow: (id) => untrack(displayRows)[id],
      gameOf: (row) => priceGame(row, picked.game || gameIdFromHost()),
      compKeyOf: priceCheckKey,
      loadMarket: loadMarketPrices,
      loadSlices: loadPriceSlices,
      loadCheapest: loadCheapestPrices,
      save: (row, patch) => patchRows([row.id], patch, { record: false }),
      retry: retryPrices,
      rememberDefault: (rowId, signature, pkn) => lastSuggested.set(rowId, { signature, pkn }),
    });
    return undefined;
  });

  /**
   * Row pricing as the strategy runs see it: the rows that exist, their printing,
   * the rule each one is priced by and whether that rule's number is in the field.
   * Location, stack, qty and a note are not in here, so they cannot restart a run.
   */
  const strategyIntent = createMemo(() => storageList()
    .filter((row) => row.status === 'active' && row.cardId)
    .map((row) => [
      row.id,
      facetSignature(row),
      rowStrategyKey(row, defaults(), pricingData()),
      row.pricePkn == null ? 'none' : row.priceSuggested ? 'suggested' : 'manual',
    ].join(' '))
    .join(';'));

  /**
   * Live strategy pricing: a row whose batch or own choice names a pricing group or
   * a strategy is priced from that rule while the seller picks it, so the queue and
   * the batch total read the rule on screen instead of waiting for submit. Picking
   * another strategy re-prices, and going back to `Suggested` hands the row to the
   * suggestion run above (scan-desk/price-run.js). A price the seller typed is
   * never written, overwritten or cleared here.
   */
  watch(
    () => [strategyIntent(), pricingChoiceValue(defaults()), defaults().game, pricingData(), canUseCustomPricing(), closed(), submitIntent(), batch()?.id, strategyRetry()],
    ([intentKey, , , , , isClosed, intent]) => {
      if (props.preview || isClosed || isPriceOptionalIntent(intent)) return undefined;
      if (intentKey !== lastStrategyIntent) {
        lastStrategyIntent = intentKey;
        strategyRetryAttempt = 0;
      }
      void priceStrategyRows();
      return undefined;
    },
  );

  function scheduleStrategyRetry() {
    if (strategyRetryTimer) return;
    if (strategyRetryAttempt >= STRATEGY_RETRY_DELAYS.length) return;
    const delay = STRATEGY_RETRY_DELAYS[strategyRetryAttempt];
    strategyRetryAttempt += 1;
    strategyRetryTimer = setTimeout(() => {
      strategyRetryTimer = null;
      setStrategyRetry((n) => n + 1);
    }, delay);
  }

  /** One row's note under its price: why a rule left it without one, or none. */
  function writeStrategyNote(rowId, reason) {
    setPricingReasons((current) => {
      if (!reason) {
        if (!current[rowId]) return current;
        const next = { ...current };
        delete next[rowId];
        return next;
      }
      if (current[rowId] === reason) return current;
      return { ...current, [rowId]: reason };
    });
  }

  /**
   * The row is priced by no rule any more: forget what its runs wrote, clear the
   * note, and — while the suggestion pipeline owns the row — release its claim so
   * the price on screen is a suggestion again, not another strategy's number.
   */
  function clearStrategyInFlight(rowId, ask) {
    const active = strategyInFlight.get(rowId);
    if (!active) return;
    active.delete(ask);
    if (!active.size) strategyInFlight.delete(rowId);
  }

  function forgetStrategyRow(row) {
    strategyWritten.delete(row.id);
    strategyInFlight.delete(row.id);
    writeStrategyNote(row.id, '');
    const picked = untrack(defaults);
    if (effectiveRowPricing(row, picked) == null && !rowOwnPricing(row)?.none) {
      releaseUnsettled([row], new Set(), priceBooks());
      setPriceRetry((n) => n + 1);
    }
  }

  /** The comps of one read, for a row: its exact printing, or the card as a whole. */
  function compForPrice(prices, row) {
    return prices[priceCheckKey(row)] || prices[String(row.cardId)] || null;
  }

  async function priceStrategyRows() {
    if (!untrack(canUseCustomPricing)) return;
    const picked = untrack(defaults);
    const data = untrack(pricingData);
    const rowsNow = untrack(storageList);
    const todo = [];
    const live = new Set();
    for (const row of rowsNow) {
      if (row.status !== 'active' || !row.cardId) continue;
      live.add(row.id);
      const key = rowStrategyKey(row, picked, data);
      const strategy = resolveRowStrategy(row, picked, data);
      if (!strategy) {
        // `Suggested`, `None`, or a rule the seller deleted in the Pricer.
        if (strategyWritten.has(row.id) || strategyInFlight.has(row.id)) forgetStrategyRow(row);
        continue;
      }
      if (!isStrategyPricedRow(row)) {
        // A price the seller typed owns this row: its claims are dropped, so
        // emptying the field asks its rule again, and no note of ours is left
        // under a number we did not write.
        strategyInFlight.delete(row.id);
        strategyWritten.delete(row.id);
        writeStrategyNote(row.id, '');
        continue;
      }
      const signature = facetSignature(row);
      const ask = `${signature}~${key}`;
      const inFlight = strategyInFlight.get(row.id);
      if (shouldSkipStrategyRow(row, { signature, key, ask, inFlight, written: strategyWritten.get(row.id) })) continue;
      if (inFlight) inFlight.add(ask);
      else strategyInFlight.set(row.id, new Set([ask]));
      todo.push({ row, signature, key, ask, strategy });
    }
    // Rows that left the queue take their bookkeeping with them.
    for (const id of new Set([...strategyInFlight.keys(), ...strategyWritten.keys()])) {
      if (!live.has(id)) {
        strategyInFlight.delete(id);
        strategyWritten.delete(id);
      }
    }
    if (!todo.length) return;
    const defaultGame = String(picked.game || gameIdFromHost() || 'pokemon');
    const handedToSave = new Set();
    const handOffWrites = (writes) => {
      if (!writes.length) return;
      for (const w of writes) handedToSave.add(`${w.itemId}\0${w.ask}`);
      void saveStrategyPriceWrites(writes);
    };
    let anyFailed = false;
    const missingCmLive = [];
    const uncachedGroups = new Map();
    const instantWrites = [];

    // Fast path (~0.1ms): evaluate any row whose unified comp is already in RAM
    // without touching the network or flashing the loading bar.
    for (const one of todo) {
      const rowGame = priceGame(one.row, defaultGame);
      const itemReq = priceCheckItem(one.row);
      const itemKey = priceCheckKey(itemReq);
      const cacheKey = `${rowGame}:${itemKey}`;
      if (marketCompCache.has(cacheKey)) {
        const comp = marketCompCache.get(cacheKey);
        const cardKey = `${rowGame}:${one.row.cardId}`;
        if (needsLiveCardmarketFetch(comp, one.strategy) && !cmPrefetched.has(cardKey) && !props.preview) {
          missingCmLive.push({ one, rowGame, itemReq });
          continue;
        }
        const write = evaluateStrategyChunkRow(one, comp ? { [itemKey]: comp } : {});
        if (write) instantWrites.push(write);
        continue;
      }
      const existing = uncachedGroups.get(rowGame);
      if (existing) existing.push(one);
      else uncachedGroups.set(rowGame, [one]);
    }
    if (instantWrites.length) {
      strategyRetryAttempt = 0;
      handOffWrites(instantWrites);
    }

    const startedAt = Date.now();
    let checkedCount = 0;
    const uncachedTotal = [...uncachedGroups.values()].reduce((sum, list) => sum + list.length, 0);
    if (uncachedTotal > 0) {
      setPricingProgress({
        phase: 'dump',
        label: 'Checking weekly & daily dumps…',
        done: 0,
        total: uncachedTotal,
        startedAt,
      });
    }
    try {
      for (const [rowGame, items] of uncachedGroups.entries()) {
        for (let at = 0; at < items.length; at += PRICE_CHECK_LIMIT) {
          const chunk = items.slice(at, at + PRICE_CHECK_LIMIT);
          const loaded = await loadMarketPrices(chunk.map((one) => one.row), rowGame);
          const prices = loaded.ok ? loaded.prices : null;
          checkedCount += chunk.length;
          setPricingProgress({
            phase: 'dump',
            label: 'Checking weekly & daily dumps…',
            done: checkedCount,
            total: uncachedTotal,
            startedAt,
          });
          if (!prices) {
            for (const one of chunk) clearStrategyInFlight(one.row.id, one.ask);
            anyFailed = true;
            continue;
          }
          strategyRetryAttempt = 0;
          const writes = [];
          for (const one of chunk) {
            const itemReq = priceCheckItem(one.row);
            const comp = prices[priceCheckKey(itemReq)] || prices[String(one.row.cardId)] || null;
            const cardKey = `${rowGame}:${one.row.cardId}`;
            if (needsLiveCardmarketFetch(comp, one.strategy) && !cmPrefetched.has(cardKey) && !props.preview) {
              missingCmLive.push({ one, rowGame, itemReq });
              continue;
            }
            const write = evaluateStrategyChunkRow(one, prices);
            if (write) writes.push(write);
          }
          handOffWrites(writes);
        }
      }

      if (missingCmLive.length) {
        let liveDone = 0;
        const liveTotal = missingCmLive.length;
        for (let i = 0; i < missingCmLive.length; i += 5) {
          const batchLive = missingCmLive.slice(i, i + 5);
          setPricingProgress({
            phase: 'live',
            label: 'Fetching missing Cardmarket prices live…',
            done: liveDone,
            total: liveTotal,
            startedAt,
          });
          const byGame = new Map();
          for (const entry of batchLive) {
            const g = entry.rowGame;
            if (!byGame.has(g)) byGame.set(g, []);
            byGame.get(g).push(entry);
          }
          let stopChallenge = false;
          for (const [g, entries] of byGame.entries()) {
            for (const entry of entries) cmPrefetched.add(`${g}:${entry.one.row.cardId}`);
            try {
              const liveRes = await fetchCardmarketLivePrices(
                entries.map((e) => ({ ...e.itemReq, game: g, basis: normalizeStrategy(e.one.strategy).basis })),
                await token(),
                { game: g },
              );
              if (liveRes?.challenge) stopChallenge = true;
            } catch (_) {
              // Fall through to re-check whatever is available.
            }
            const refreshedRes = await loadMarketPrices(entries.map((e) => e.one.row), g, { force: true });
            const refreshed = refreshedRes.ok && refreshedRes.prices ? refreshedRes.prices : {};
            const writes = [];
            for (const entry of entries) {
              const write = evaluateStrategyChunkRow(entry.one, refreshed);
              if (write) writes.push(write);
            }
            handOffWrites(writes);
          }
          liveDone += batchLive.length;
          setPricingProgress({
            phase: 'live',
            label: 'Fetching missing Cardmarket prices live…',
            done: liveDone,
            total: liveTotal,
            startedAt,
          });
          if (stopChallenge) break;
        }
      }
    } finally {
      for (const one of todo) {
        if (!handedToSave.has(`${one.row.id}\0${one.ask}`)) {
          clearStrategyInFlight(one.row.id, one.ask);
        }
      }
      setPricingProgress(null);
    }
    if (anyFailed) scheduleStrategyRetry();
  }

  /**
   * One row's outcome of a strategy read. The live row is re-read first: a scan, a
   * re-pick or a price typed while the comps were on their way is not overwritten
   * by what an older question found out. Returns a pending write descriptor when
   * the server row needs updating, or null when already up to date.
   */
  function evaluateStrategyChunkRow(one, prices) {
    const current = untrack(displayRows)[one.row.id];
    const liveDefaults = untrack(defaults);
    const liveData = untrack(pricingData);
    if (!current || current.status !== 'active' || !current.cardId) {
      strategyWritten.delete(one.row.id);
      strategyInFlight.delete(one.row.id);
      return null;
    }
    if (facetSignature(current) !== one.signature || rowStrategyKey(current, liveDefaults, liveData) !== one.key) {
      // Another rule, game or printing now owns the row: drop only this stale ask so
      // a newer run's price and note are never overwritten by a late response.
      clearStrategyInFlight(one.row.id, one.ask);
      return null;
    }
    if (!isStrategyPricedRow(current)) {
      // A price the seller typed owns the row: their number, and no note of ours.
      clearStrategyInFlight(one.row.id, one.ask);
      strategyWritten.delete(one.row.id);
      writeStrategyNote(one.row.id, '');
      return null;
    }
    const res = evaluateStrategyPrice(current, compForPrice(prices, current), one.strategy);
    writeStrategyNote(current.id, res.ok ? '' : res.reason);
    const next = res.ok ? res.pricePkn : null;
    strategyWritten.set(current.id, { signature: one.signature, key: one.key, pkn: next });
    if (rowHoldsStrategyPrice(current, next)) return null;
    return { itemId: current.id, patch: { pricePkn: next, priceSuggested: res.ok }, ask: one.ask };
  }

  /**
   * Persist a chunk of live strategy prices in one bulk request instead of
   * firing up to 100 parallel single-item patches against the batch row lock.
   * Falls back per-row if one item became stale/removed, and schedules a retry
   * on transient server/network failures.
   */
  async function saveStrategyPriceWrites(writes) {
    if (!writes.length) return;
    try {
      if (writes.length === 1) {
        const ok = await patchRows([writes[0].itemId], writes[0].patch, { record: false });
        if (!ok) {
          strategyWritten.delete(writes[0].itemId);
          scheduleStrategyRetry();
        }
        return;
      }
      const holdToken = `${Date.now()}-${Math.random()}`;
      const ids = writes.map((w) => w.itemId);
      setPending((state) => {
        const next = { ...state };
        for (const w of writes) next[w.itemId] = [...(next[w.itemId] || []), { token: holdToken, changes: w.patch }];
        return next;
      });
      let bulkErr = null;
      try {
        await bulkEdit(writes.map(({ itemId, patch }) => ({ itemId, patch })));
      } catch (err) {
        bulkErr = err;
      } finally {
        setPending((state) => {
          const next = { ...state };
          for (const id of ids) {
            next[id] = (next[id] || []).filter((held) => held.token !== holdToken);
            if (!next[id].length) delete next[id];
          }
          return next;
        });
      }
      if (!bulkErr) return;
      if (bulkErr.status === 400 || bulkErr.status === 409 || bulkErr.code === 'bulk_invalid') {
        // One row in the chunk may have been removed/submitted while comps loaded:
        // save the remaining live rows individually so one stale row never blocks the rest.
        const live = untrack(displayRows);
        for (const w of writes) {
          const row = live[w.itemId];
          if (!row || row.status !== 'active' || !isStrategyPricedRow(row)) continue;
          await patchRows([w.itemId], w.patch, { record: false });
        }
        return;
      }
      for (const w of writes) {
        strategyWritten.delete(w.itemId);
      }
      scheduleStrategyRetry();
    } finally {
      for (const w of writes) clearStrategyInFlight(w.itemId, w.ask);
    }
  }

  /**
   * One click to the market a row was priced from: the stored match opens
   * directly, otherwise the redirect, otherwise a search of that market. Says so
   * when the card has no page there at all.
   */
  function openRowMarket(row) {
    if (!accountSilver()) return;
    const ref = marketRefForRow(row, defaults(), pricingData());
    if (!ref) return;
    void openCardMarketSource(row, ref.source, priceGame(row, defaults().game || gameIdFromHost())).then((found) => {
      if (!found) pushToast({ id: `market-${row.id}`, text: `No ${ref.market} page for this card.` });
    });
  }

  function openRowMarketSource(row, source) {
    if (!row?.cardId) return;
    if (!source) {
      openRowMarket(row);
      return;
    }
    const label = source === 'cardtrader' ? 'CardTrader' : source === 'tcgplayer' ? 'TCGplayer' : 'Cardmarket';
    void openCardMarketSource(row, source, priceGame(row, defaults().game || gameIdFromHost())).then((found) => {
      if (!found) pushToast({ id: `market-${row.id}-${source}`, text: `No ${label} page for this card.` });
    });
  }

  watch(() => [list(), images()], ([rowsNow, shots]) => {
    if (props.preview) return undefined;
    const wanted = rowsNow.filter((row) => row.hasImage && (row.recognitionState !== 'matched' || !row.cardId) && !shots[row.id]);
    if (!wanted.length) return undefined;
    let cancelled = false;
    (async () => {
      const t = await token();
      for (const row of wanted.slice(0, 6)) {
        try {
          const url = await fetchScanImage(t, row.id);
          if (!cancelled) setImages((current) => ({ ...current, [row.id]: url }));
        } catch (_) {
          if (!cancelled) setImages((current) => ({ ...current, [row.id]: 'none' }));
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  });

  // ---------------------------------------------------------------- session actions

  async function regenerate() {
    try {
      const t = await token();
      const data = await scanApi.regenerate(t, session().id);
      setPairing(() => data.pairing);
    } catch (err) {
      if (err.code === 'session_expired') startSession(batch()?.id);
      else setError(err.message);
    }
  }

  async function sessionAction(action, extra) {
    try {
      if (action === 'disconnect') intentionalDisconnect = true;
      const id = session().id;
      const t = await token();
      const data = action === 'disconnect'
        ? await scanApi.disconnect(t, id)
        : action === 'pause'
          ? await scanApi.pause(t, id, extra)
          : await scanApi.end(t, id, extra);
      setSession(() => data.session);
      setPairing(() => data.pairing || null);
      if (action === 'disconnect') {
        setIdleDisconnectNote(false);
        wasPhoneConnected = false;
      }
      if (action === 'end') rememberActiveSession('');
    } catch (err) {
      setError(err.message);
    }
  }

  function togglePause() {
    const current = session();
    if (current && current.status === 'connected') sessionAction('pause', !current.paused);
  }

  async function submit(targets = pendingTargets) {
    if (props.preview) {
      setConfirmOpen(false);
      setError(SCAN_PREVIEW_ERROR);
      return;
    }
    const b = batch();
    if (submitting() || !b?.id) return;
    // Taken before the first await, exactly as `switchTab` takes its own: the tab
    // strip stays clickable while a submit is in flight, so a seller who moves to
    // another tab retires this one and none of its answers — the batch, the rows,
    // the session, the pricing notes or the error — can land on the new tab.
    const gen = tabGen.current;
    const live = () => gen === tabGen.current;
    const intent = submitIntent();
    const nextTargets = isPriceOptionalIntent(intent)
      ? { pokoin: true, cardtrader: false }
      : {
        pokoin: targets?.pokoin !== false,
        cardtrader: targets?.cardtrader === true,
      };
    pendingTargets = nextTargets;
    setSubmitting(true);
    setError('');
    setPricingNote({ text: '', failed: false });
    setPricingReasons({});
    try {
      const t = await token();
      const data = await scanApi.submit(t, b.id, submitKey, intent, nextTargets);
      if (!live()) return;
      setBatch((current) => ({ ...current, ...data.batch }));
      setConfirmOpen(false);
      setProblems({});
      if (data.cardtrader && !data.cardtrader.skipped) {
        trackCardTraderPush(b.id, data.cardtrader, list());
      }
      if (data.cardtrader && data.cardtrader.ok === false && !data.cardtrader.pending) {
        setError(cardtraderRefusalLine(data.cardtrader.errors, list()));
        const refused = Array.isArray(data.cardtrader.errors) ? data.cardtrader.errors : [];
        setProblems(Object.fromEntries(refused
          .filter((entry) => entry?.itemId)
          .map((entry) => [entry.itemId, entry.error || 'CardTrader refused this card.'])));
      }
      // Pricing runs once per group and once per strategy the rows named
      // (`rowPricing`); the submit stands whatever happens here.
      const rowsNow = list();
      const result = data.result || {};
      const pricingBodies = pricingApplyBodies(result, rowsNow);
      if (pricingBodies.length || batchPricingWasAsked(result)) {
        setPricingNote({ text: 'Pricing the new listings…', failed: false });
        const answers = [];
        const failed = [];
        for (const body of pricingBodies) {
          try {
            answers.push(await applyPricing(body, await token()));
          } catch (_) {
            failed.push(body);
          }
          if (!live()) return;
        }
        const lines = [pricingSummaryLine(result, rowsNow, answers, pricingData(), pricingCtx())];
        if (failed.length) lines.push(pricingFailedLine(failed));
        setPricingNote({ text: lines.join('. '), failed: failed.length > 0 });
        setPricingReasons(pricingRowReasons(result, rowsNow, answers));
      }
      if (data.batch?.status === 'submitted') {
        rememberActiveSession('');
        // The submitted tab is no longer open: the strip must stop offering it.
        void loadOpenTabs();
      }
      const snapshot = await scanApi.batch(t, b.id);
      if (!live()) return;
      dispatch({ type: 'items', items: snapshot.items });
      setSession(() => snapshot.session);
    } catch (err) {
      if (!live()) return;
      setConfirmOpen(false);
      if (err.code === 'not_ready') {
        setProblems(Object.fromEntries(err.problems.map((p) => [p.itemId, p.reason])));
        const rowsNow = list();
        const first = rowsNow.findIndex((row) => err.problems.some((p) => p.itemId === row.id));
        if (first >= 0) setFocusId(rowsNow[first].id);
      }
      setError(err.message || (intent === 'safe' ? 'Could not add to Safe.' : intent === 'collection' ? 'Could not add to collection.' : 'Could not add to inventory.'));
    } finally {
      // A tab switch retired this submit and cleared the flag itself
      // (`resetBatchLocalState`); only this tab's own desk turns it back off.
      if (live()) setSubmitting(false);
    }
  }

  async function newBatch() {
    // The batch being replaced is gone: retire its frames and its in-flight answers.
    tabGen.next();
    // `submit` leaves the flag to whichever tab is still current, so retiring one
    // here clears it rather than leaving the desk disabled for good.
    setSubmitting(false);
    submitKey = newSubmitKey();
    setPricingNote({ text: '', failed: false });
    setPricingReasons({});
    loadPricing();
    pricesAsked = new Set();
    priceTouched = new Map();
    suggestedFor = new Map();
    priceFailures = new Map();
    priceRetryAt = new Map();
    lastSuggested = new Map();
    marketCompCache.clear();
    marketCompInFlight.clear();
    cmPrefetched.clear();
    strategyWritten = new Map();
    strategyInFlight = new Map();
    clearTimeout(strategyRetryTimer);
    strategyRetryTimer = null;
    strategyRetryAttempt = 0;
    lastStrategyIntent = '';
    dispatch({ type: 'reset', items: [] });
    setBatch(null);
    await startSession();
    await loadOpenTabs();
  }

  // ---------------------------------------------------------------- render

  const waiting = () => session()?.status === 'waiting' && pairing();
  const expiresIn = () => {
    const pair = pairing();
    return pair ? Math.max(0, Math.round((Date.parse(pair.expiresAt) - (now() + serverOffset())) / 1000)) : 0;
  };
  const perfOn = () => typeof window !== 'undefined' && new URLSearchParams(location.search).get('perf') === '1';
  const confirmCopy = () => {
    const rowsCount = counts().rows;
    if (submitIntent() === 'collection') return `${rowsCount} cards go into your collection.`;
    if (submitIntent() === 'safe') return `${rowsCount} cards go into your Trade Safe for live trading and valuation.`;
    if (pendingTargets.cardtrader && pendingTargets.pokoin) return `${rowsCount} listings go live on Pokoin and CardTrader now.`;
    if (pendingTargets.cardtrader) return `${rowsCount} products go to CardTrader now.`;
    return `${rowsCount} listings go live on Pokoin now.`;
  };

  return (
    <Show
      when={!booting() || error()}
      fallback={<ScanDeskSkeleton view={view()} zoom={gridZoom()} rail={<StockNav railOnly />} />}
    >
    <div class="page desk scan-desk" ref={morph.ref}>
      <Show when={props.preview}>
        <p class="scan-preview-banner" role="status">{SCAN_PREVIEW_BANNER}</p>
      </Show>
      <header class="scan-head">
        <div class="scan-head-title">
          <div class="mypokoin-kicker-row">
            <p class="page-kicker">Seller · Scan</p>
            <StockNav railOnly />
          </div>
          <h1 class="page-title">Scan cards</h1>
        </div>
        <div class={`scan-status tone-${phaseInfo().tone}`} role="status" aria-live="polite">
          <span class="dot" aria-hidden="true" />
          <span>{session()?.paused ? 'Paused' : phaseInfo().text}</span>
          <Show when={streamStatus() === 'reconnecting'}><span class="scan-sub">· dashboard reconnecting</span></Show>
          <Show when={counts().cards}><span class="scan-sub">· {counts().cards} in queue</span></Show>
        </div>
        <Show when={savedDefaultsChoice() && !closed()}>
          <button
            type="button"
            class="scan-defaults-auto"
            title="Clear remembered batch default choice"
            onClick={clearRememberedDefaultsChoice}
          >
            Auto: {defaultsChoiceLabel(savedDefaultsChoice())} ×
          </button>
        </Show>
        <div class="scan-head-actions">
          <Show when={session()?.status === 'connected'}>
            <button type="button" class="btn ghost" onClick={togglePause}>{session().paused ? 'Resume' : 'Pause'}</button>
            <button type="button" class="btn ghost" onClick={() => sessionAction('disconnect')}>Disconnect</button>
          </Show>
          <Show when={session() && session().status === 'ended' && !closed()}>
            <button type="button" class="btn" onClick={() => startSession(batch()?.id)}>Start new session</button>
          </Show>
          <Show when={connectMinimized() && !closed() && session()?.status !== 'connected'}>
            <button
              type="button"
              class="btn ghost scan-connect-open"
              aria-expanded="false"
              onClick={() => chooseConnectMinimized(false)}
            >
              Connect the phone
            </button>
          </Show>
          <button type="button" class="btn ghost icon-btn" onClick={() => setHelpOpen(true)} aria-label="Keyboard shortcuts" title="Keyboard shortcuts (?)">?</button>
          <a class="btn ghost" href="/mypokoin">MyPokoin</a>
        </div>
      </header>

      <Show when={!props.preview && (openTabs().length > 0 || batch()?.id)}>
        <nav class="scan-tabs pt-tabs" role="tablist" aria-label="Scan tabs">
          <For each={openTabs()}>
            {(tab, index) => {
              const isCurrent = () => tab.id === batch()?.id;
              // The tab on screen counts the queue in front of the seller; the
              // others count what the server last said, until the next reload.
              const tabCards = () => tabCardCount(tab, { current: isCurrent(), cards: counts().cards });
              const tabLabel = () => (tab.title && String(tab.title).trim()) || `Tab ${index() + 1}`;
              return (
                <div class={['pt-tab scan-tab', { on: isCurrent() }]} role="tab" aria-selected={String(isCurrent())}>
                  <Show
                    when={renamingTabId() === tab.id}
                    fallback={(
                      <button
                        type="button"
                        class="scan-tab-main"
                        disabled={tabBusy()}
                        onClick={() => switchTab(tab.id)}
                        onDblClick={() => { setRenamingTabId(tab.id); setRenameDraft(tabLabel()); }}
                        title="Click to switch tab · double-click to rename"
                      >
                        <span class="scan-tab-title">{tabLabel()}</span>
                        <Show when={tabCards() > 0}>
                          <b>{tabCards()}</b>
                        </Show>
                      </button>
                    )}
                  >
                    <input
                      type="text"
                      class="scan-tab-input"
                      value={renameDraft()}
                      maxlength={60}
                      autofocus
                      onInput={(e) => setRenameDraft(e.currentTarget.value)}
                      onBlur={() => commitRenameTab(tab.id)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') commitRenameTab(tab.id);
                        else if (e.key === 'Escape') {
                          // Back out of the name only — the queue keeps its
                          // selection and the bulk bar its staged edits.
                          e.preventDefault();
                          e.stopPropagation();
                          setRenamingTabId('');
                        }
                      }}
                    />
                  </Show>
                  <Show when={isCurrent() && renamingTabId() !== tab.id}>
                    <button
                      type="button"
                      class="scan-tab-act"
                      aria-label={`Rename ${tabLabel()}`}
                      title="Rename tab"
                      onClick={(e) => { e.stopPropagation(); setRenamingTabId(tab.id); setRenameDraft(tabLabel()); }}
                    >✎</button>
                  </Show>
                  <Show when={openTabs().length > 1 || tabCards() > 0}>
                    <button
                      type="button"
                      class="scan-tab-act is-close"
                      aria-label={`Close ${tabLabel()}`}
                      title="Close tab"
                      disabled={tabBusy()}
                      onClick={(e) => closeTab(tab, e)}
                    >×</button>
                  </Show>
                </div>
              );
            }}
          </For>
          <button
            type="button"
            class="pt-tab scan-tab-new"
            disabled={tabBusy() || openTabs().length >= 20}
            onClick={createNewTab}
            title="Open a new isolated scan tab (keeps your phone paired)"
          >
            + New tab
          </button>
        </nav>
      </Show>

      <Show when={submitting()}>
        <div class="scan-ct-progress" role="status" aria-live="polite">
          <div class="scan-ct-progress-head">
            <strong>
              {pendingTargets?.cardtrader
                ? `Listing ${counts().rows} ${counts().rows === 1 ? 'card' : 'cards'} on Pokoin & queueing CardTrader…`
                : `Listing ${counts().rows} ${counts().rows === 1 ? 'card' : 'cards'}…`}
            </strong>
            <span class="scan-ct-progress-note">Saving your batch now</span>
          </div>
          <div class="scan-submit-progress-track">
            <div class="scan-submit-progress-bar" />
          </div>
        </div>
      </Show>

      <Show when={!submitting() && ctPush()}>
        {(job) => {
          const pct = () => (job().total > 0 ? Math.min(100, Math.round((job().done / job().total) * 100)) : 0);
          return (
            <div class={['scan-ct-progress', { 'is-done': !job().pending && job().ok, 'is-warn': !job().pending && !job().ok }]} role="status" aria-live="polite">
              <div class="scan-ct-progress-head">
                <strong>
                  <Show
                    when={job().pending}
                    fallback={job().ok
                      ? `Listed ${job().succeeded}/${job().total} on CardTrader`
                      : `CardTrader finished: ${job().succeeded}/${job().total} listed (${job().failed} failed)`}
                  >
                    {`Listing on CardTrader: ${job().done}/${job().total} (${pct()}%)`}
                  </Show>
                </strong>
                <span class="scan-ct-progress-note">
                  {job().pending ? 'Pokoin listings are live — you can start a new batch now' : (job().errorLine || 'All synced')}
                </span>
                <Show when={!job().pending}>
                  <button type="button" class="linkish" onClick={() => setCtPush(null)}>Dismiss</button>
                </Show>
              </div>
              <div class="scan-ct-progress-track">
                <div class={['scan-ct-progress-bar', { 'is-active': job().pending }]} style={{ width: `${job().pending ? Math.max(4, pct()) : 100}%` }} />
              </div>
            </div>
          );
        }}
      </Show>

      <Show when={error()}>
        <p class="scan-alert" role="alert">{error()} <button type="button" onClick={() => setError('')}>Dismiss</button></p>
      </Show>

      <Show when={!connectMinimized()}>
        <Show
          when={waiting() && !closed()}
          fallback={(
            <Show when={!closed() && !session()}>
              <section class="scan-connect is-loading" aria-label="Connect your phone" aria-busy="true">
                <div class="scan-connect-main">
                  <div class="scan-connect-head">
                    <h2>Connect your phone</h2>
                    <button
                      type="button"
                      class="btn ghost scan-connect-min"
                      aria-expanded="true"
                      title="Minimize phone pairing card"
                      onClick={() => chooseConnectMinimized(true)}
                    >
                      Minimize
                    </button>
                  </div>
                  <p class="scan-connect-step">Preparing pairing code…</p>
                  <p class="scan-pin scan-pin-skeleton" aria-hidden="true">
                    <span /><span /><span /><span />
                  </p>
                </div>
                <div class="scan-qr scan-qr-skeleton" aria-hidden="true" />
              </section>
            </Show>
          )}
        >
          <section class="scan-connect" aria-label="Connect your phone">
            <div class="scan-connect-main">
              <div class="scan-connect-head">
                <h2>{idleDisconnectNote() ? 'Reconnect phone' : 'Connect your phone'}</h2>
                <button
                  type="button"
                  class="btn ghost scan-connect-min"
                  aria-expanded="true"
                  title="Minimize phone pairing card"
                  onClick={() => chooseConnectMinimized(true)}
                >
                  Minimize
                </button>
              </div>
              <Show
                when={idleDisconnectNote()}
                fallback={<p class="scan-connect-step">Type the code on <strong>scan.pokoin.com/connect</strong>, or scan the QR code</p>}
              >
                <p class="scan-connect-step">Phone disconnected after 10 minutes without a scan. Pair again to continue this batch.</p>
              </Show>
              <p class="scan-pin" aria-label={`Pairing code ${pairing().pin.split('').join(' ')}`}>
                <For each={pairing().pin.split('')}>{(digit) => <span>{digit}</span>}</For>
              </p>
              <p class="scan-connect-meta">
                {expiresIn() > 0 ? `Code expires in ${Math.floor(expiresIn() / 60)}:${String(expiresIn() % 60).padStart(2, '0')}` : 'Code expired'}
                {' · '}
                <button type="button" class="linkish" onClick={regenerate}>New code</button>
              </p>
            </div>
            <QrBlock secret={pairing().qrSecret} pin={pairing().pin} />
          </section>
        </Show>
      </Show>

      <Show
        when={closed()}
        fallback={(
          <>
            <section class="scan-intent" aria-label="What do you want to do?">
              <p class="scan-intent-label">What do you want to do?</p>
              <div class="scan-intent-seg" role="group">
                <button
                  type="button"
                  class={submitIntent() === 'list' ? 'on' : ''}
                  aria-pressed={String(submitIntent() === 'list')}
                  data-testid="scan-intent-list"
                  onClick={() => chooseSubmitIntent('list')}
                >
                  List for sale
                </button>
                <button
                  type="button"
                  class={submitIntent() === 'collection' ? 'on' : ''}
                  aria-pressed={String(submitIntent() === 'collection')}
                  data-testid="scan-intent-collection"
                  onClick={() => chooseSubmitIntent('collection')}
                >
                  Add to collection
                </button>
                <button
                  type="button"
                  class={submitIntent() === 'safe' ? 'on' : ''}
                  aria-pressed={String(submitIntent() === 'safe')}
                  data-testid="scan-intent-safe"
                  onClick={() => chooseSubmitIntent('safe')}
                >
                  Add to Safe
                </button>
              </div>
            </section>
            <DefaultsBar
              defaults={defaults()}
              showPricing={submitIntent() === 'list'}
              silver={canUseCustomPricing()}
              pricing={pricingData()}
              currencyCtx={pricingCtx()}
              pricingHref={props.preview ? '/mypokoin/pricer?mypokoinPreview' : '/mypokoin/pricer'}
              onCreatePricing={(kind) => setPricingModal({ kind, item: null })}
              onEditPricing={(kind, id) => {
                const data = pricingData();
                const item = kind === 'group'
                  ? (data?.groups || []).find((g) => String(g.id) === String(id)) || null
                  : (data?.strategies || []).find((st) => String(st.id) === String(id)) || null;
                if (item) setPricingModal({ kind, item });
              }}
              boxes={knownBoxes()}
              suggestion={boxSuggestion()}
              stackOff={stackOff()}
              onTouched={markLocationTouched}
              onStackSetupChange={setStackSetupOpen}
              api={(api) => { defaultsBar = api; }}
              stackFull={stackFull()}
              onChange={setDefaults}
              cursorForStack={cursorForStack}
              locationRef={(el) => { locationInput = el; }}
              stackButtonRef={(el) => { stackButton = el; }}
            />
          </>
        )}
      >
        <section class="scan-done">
          <h2>
            {batch().status === 'submitted'
              ? (batch().submitResult?.intent === 'collection'
                ? `Added ${batch().submitResult?.cards ?? counts().cards} cards to your collection`
                : `Added ${batch().submitResult?.cards ?? counts().cards} cards to Inventory`)
              : 'Batch discarded'}
          </h2>
          <p>
            {batch().submitResult?.intent === 'collection'
              ? `${batch().submitResult?.ownership ?? 0} collection records saved. None listed for sale.`
              : batch().submitResult?.paused
                ? `${batch().submitResult?.listings ?? 0} listings added, ${batch().submitResult.paused} paused until priced (also added to your collection).`
                : `${batch().submitResult?.listings ?? 0} listings are live (also added to your collection).`}
          </p>
          <Show when={pricingNote().text}>
            <p class={['scan-pricing-note', { bad: pricingNote().failed }]} role="status" data-testid="scan-pricing-note">{pricingNote().text}</p>
          </Show>
          <div class="scan-done-actions">
            <Show
              when={batch().submitResult?.intent === 'safe'}
              fallback={<a class="btn ghost" href={marketUrl('/mypokoin/collection')}>View collection</a>}
            >
              <a class="btn ghost" href={marketUrl('/mypokoin/safe')}>Open Trade Safe</a>
            </Show>
            <Show when={batch().submitResult?.intent !== 'collection' && batch().submitResult?.intent !== 'safe'}>
              <a class="btn ghost" href="/mypokoin">Open MyPokoin</a>
            </Show>
            <button type="button" class="btn" onClick={newBatch}>Scan another batch</button>
          </div>
        </section>
      </Show>

      <Show when={!closed()}>
        <ManualAddBar
          draft={draft()}
          qtyRef={(el) => { draftQtyInput = el; }}
          qtyInput={() => draftQtyInput}
          searchRef={(el) => { addSearchInput = el; }}
          onPickCard={startDraft}
          onDraftChange={(next) => setDraft(() => next)}
          onCreate={() => commitDraft({ keep: false })}
          onCreateCopy={() => commitDraft({ keep: true })}
          onCancelDraft={() => {
            setDraft(null);
            focusAddSearch();
          }}
        />
      </Show>

      <div class="scan-toolbar">
        <span class="scan-counts">
          <Show
            when={queueFilterOn()}
            fallback={(
              <>
                <strong>{shownCounts().cards}</strong> {shownCounts().cards === 1 ? 'card' : 'cards'} · {shownCounts().rows} {shownCounts().rows === 1 ? 'row' : 'rows'}
              </>
            )}
          >
            <strong>{list().length}</strong>/{storageList().length} shown
          </Show>
          {counts().merged ? ` · ${counts().merged} repeat${counts().merged === 1 ? '' : 's'} merged` : ''}
          <Show when={valueLabel() || selectedValueLabel()}>
            <span class="scan-value-pair">
              <Show when={valueLabel()}><span class="scan-val-pill">{valueLabel()}</span></Show>
              <Show when={selectedValueLabel()}><span class="scan-val-pill is-selected">{selectedValueLabel()}</span></Show>
            </span>
          </Show>
          <Show when={!isPriceOptionalIntent() && value().unpricedRows > 0}>
            <span class="chip warn">· {value().unpricedCards} not priced yet</span>
          </Show>
          <Show when={counts().needsReview}>
            <button type="button" class="chip warn" onClick={() => handleCommand({ command: 'nextAttention' })}>{counts().needsReview} to check</button>
          </Show>
          <Show when={counts().noPrinting}><span class="chip bad">{counts().noPrinting} unidentified</span></Show>
          <Show when={counts().noPrice && submitIntent() === 'list'}><span class="chip warn">{counts().noPrice} need a price</span></Show>
        </span>
        <div class="scan-view-tools">
          <div class="sd-seg scan-view-seg" role="group" aria-label="Queue view">
            <For each={SCAN_VIEWS}>
              {(name) => (
                <button
                  type="button"
                  class={view() === name ? 'on' : ''}
                  aria-pressed={String(view() === name)}
                  title={name === 'grid' ? 'Show the batch as cards' : 'Show the batch as a table'}
                  onClick={() => chooseView(name)}
                >
                  {name === 'table' ? 'Table' : 'Grid'}
                </button>
              )}
            </For>
          </div>
          <Show when={view() === 'grid'}>
            <GridZoomControl value={gridZoom()} onChange={chooseGridZoom} />
          </Show>
          <ConditionFilter
            compact
            emptyLabel="Condition"
            value={conditionFilter()}
            onChange={chooseConditionFilter}
            counts={conditionCounts()}
            ariaLabel="Filter scan queue by condition"
          />
          <label class="scan-sort-select" title="Sort queue by column or card field">
            <span class="scan-sort-icon" aria-hidden="true">⇅</span>
            <select
              aria-label="Sort cards"
              prop:value={scanSortValue(effectiveSort(), { isCollection: isPriceOptionalIntent() })}
              onChange={(event) => chooseSort(parseScanSort(event.currentTarget.value, { isCollection: isPriceOptionalIntent() }))}
            >
              <For each={sortDropdownOptions()}>
                {(opt) => (
                  <option
                    value={opt.value}
                    selected={opt.value === scanSortValue(effectiveSort(), { isCollection: submitIntent() === 'collection' })}
                  >
                    {opt.label}
                  </option>
                )}
              </For>
            </select>
          </label>
        </div>
        <label class={['scan-batch-lookup', { 'has-value': batchQueryOn() }]}>
          <svg class="scan-batch-lookup-icon" viewBox="0 0 20 20" width="14" height="14" fill="none" aria-hidden="true">
            <circle cx="9" cy="9" r="5.5" stroke="currentColor" stroke-width="1.8" />
            <path d="m13.3 13.3 3.4 3.4" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
          </svg>
          <input
            type="search"
            class="scan-batch-lookup-input"
            value={batchQuery()}
            onInput={(e) => setBatchQuery(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape' && batchQuery()) {
                e.preventDefault();
                e.stopPropagation();
                setBatchQuery('');
              }
            }}
            placeholder="Lookup in batch…"
            aria-label="Lookup cards in this batch"
          />
          <Show when={batchQueryOn()}>
            <button
              type="button"
              class="scan-batch-lookup-clear"
              aria-label="Clear batch lookup"
              title="Clear lookup"
              onClick={() => setBatchQuery('')}
            >
              ×
            </button>
          </Show>
        </label>
        <Show when={!closed()}>
          <Show
            when={submitIntent() === 'list'}
            fallback={(
              <button
                type="button"
                class="btn scan-submit"
                disabled={!counts().ready || submitting()}
                onClick={() => submit(pendingTargets)}
                title="⌘Enter"
              >
                {submitting() ? 'Adding…' : submitLabel(counts(), { intent: submitIntent() })}
              </button>
            )}
          >
            <InventoryTargets
              mode="add"
              counts={counts()}
              intent={submitIntent()}
              disabled={!counts().ready}
              busy={submitting()}
              busyLabel="Adding…"
              onSubmit={(targets) => {
                pendingTargets = targets;
                submit(targets);
              }}
            />
          </Show>
        </Show>
      </div>

      <Show when={!closed()}>
        <div
          class={['scan-pick-bar', { 'is-empty': picked().size === 0 }]}
          role="region"
          aria-label="Selected cards"
        >
          <Show
            when={view() === 'grid'}
            fallback={
              <strong class="scan-pick-count">
                {picked().size} {picked().size === 1 ? 'card' : 'cards'} selected
              </strong>
            }
          >
            <label
              class={['scan-pick-all', { 'is-disabled': list().length === 0 }]}
              title={
                list().length > 0 && list().every((row) => picked().has(row.id))
                  ? 'Deselect all cards'
                  : 'Select all cards'
              }
            >
              <input
                type="checkbox"
                aria-label="Select every card"
                disabled={list().length === 0}
                checked={list().length > 0 && list().every((row) => picked().has(row.id))}
                prop:indeterminate={picked().size > 0 && !list().every((row) => picked().has(row.id))}
                onChange={(event) =>
                  setPicked(event.currentTarget.checked ? new Set(list().map((row) => row.id)) : new Set())
                }
              />
              <strong class="scan-pick-count">
                {picked().size} {picked().size === 1 ? 'card' : 'cards'} selected
              </strong>
            </label>
          </Show>
          <BulkEditBar
            rows={list()}
            picked={picked()}
            busy={bulkBusy()}
            showPricing={submitIntent() === 'list' && canUseCustomPricing()}
            pricing={pricingData()}
            currencyCtx={pricingCtx()}
            boxes={knownBoxes()}
            defaults={defaults()}
            game={defaults().game}
            resolveBoxCursor={resolveBulkBoxCursor}
            onPopoversChange={setBulkPopoversOpen}
            api={(api) => { bulkBar = api; }}
            onApply={applyBulkEdits}
          />
          <Show when={submitIntent() === 'list' && canUseCustomPricing()}>
            <button
              type="button"
              class="btn scan-pick-price"
              disabled={picked().size === 0}
              onClick={() => setPricingFor([...picked()])}
            >
              <TagIcon size={15} /> Price
            </button>
          </Show>
          <button
            type="button"
            class="btn ghost scan-pick-clear"
            disabled={picked().size === 0}
            onClick={() => setPicked(new Set())}
          >
            Clear
          </button>
        </div>
      </Show>
      <Show when={pricingFor()}>
        {(ids) => (
          <PricerPopup
            mode="rows"
            count={ids().length}
            strategies={pricingData()?.strategies || []}
            groups={pricingData()?.groups || []}
            ctx={pricingCtx()}
            current={pricingCurrent()}
            batchLabel={batchPricingLabel()}
            previewSelectedFor={(strategy) => previewSelectedForStrategy(ids(), strategy)}
            onChoose={choosePricing}
            onCreateStrategy={createPricingStrategy}
            onCreateGroup={createPricingGroup}
            onClose={() => setPricingFor(null)}
          />
        )}
      </Show>
      <Show when={pricingModal()}>
        {(modal) => (
          <PricerPopup
            mode="rows"
            count={0}
            initialView={modal().kind}
            initialItem={modal().item}
            strategies={pricingData()?.strategies || []}
            groups={pricingData()?.groups || []}
            ctx={pricingCtx()}
            onChoose={(choice) => {
              setPricingModal(null);
              const val = choice?.kind === 'group'
                ? `group:${choice.id}`
                : choice?.kind === 'strategy'
                  ? `strategy:${choice.id}`
                  : '';
              if (val) setDefaults(pricingChoicePatch(val));
            }}
            onCreateStrategy={createPricingStrategy}
            onCreateGroup={createPricingGroup}
            onClose={() => setPricingModal(null)}
          />
        )}
      </Show>
      <Show
        when={view() === 'table'}
        fallback={(
          <QueueGrid
            boxes={knownBoxes}
            rows={list}
            numbers={rowNumbers}
            slots={rowSlots}
            images={images}
            defaults={defaults}
            picked={picked}
            focusedId={focusId}
            selected={selection}
            closed={closed}
            collection={() => isPriceOptionalIntent()}
            priceCurrency={priceCurrency}
            replacing={replaceFor}
            remapTried={remapTried}
            batchKey={() => batch()?.id || ''}
            emptyText={queueEmptyText}
            problemOf={(row) => problems()[row.id] || row.cardtraderError || rowProblem(row, { intent: submitIntent(), priced: rowPriced })}
            priceOnLoadOf={(row) => rowPriced(row)}
            chipOf={(row) => rowPricingChip(row, defaults(), pricingData(), pricingCtx())}
            marketOf={(row) => (accountSilver() ? marketRefForRow(row, defaults(), pricingData()) : null)}
            reasonOf={(row) => pricingReasons()[row.id] || ''}
            fallbackOf={(row) => (accountSilver() && submitIntent() === 'list' ? priceFallbackForRow(row) : null)}
            onPickFallback={(rowId, pricePkn) => applyPriceFallback(rowId, pricePkn)}
            api={(api) => { gridApi = api; }}
            setHost={setQueueEl}
            onTogglePick={(id, opts) => togglePicked(id, opts)}
            onFocusRow={rowFocus}
            onPatch={(id, changes) => patchRows([id], changes)}
            onPick={(id, cardId, printing) => {
              const live = list().find((r) => r.id === id);
              if (!live) return;
              markPick(live, cardId);
              patchRows([id], { cardId }, { label: 'Printing', printing });
            }}
            onOpenPhotos={(id) => setPhotoModalRowId(id)}
            onOpenComment={(id) => setCommentModalRowId(id)}
            onRemove={(id) => removeRows([id])}
            onReplaceDone={() => {
              setReplaceFor('');
              queueEl?.focus();
            }}
            onPriceEdited={(rowId) => {
              const live = untrack(displayRows)[rowId];
              if (live) priceTouched.set(rowId, facetSignature(live));
            }}
            onPriceEmptied={restoreDefaultPrice}
            onPricingChip={(id) => setPricingFor([id])}
            zoom={gridZoom}
            onOpenMarket={(id) => {
              const live = untrack(displayRows)[id];
              if (live) openRowMarket(live);
            }}
            onOpenMarketSource={(id, source) => {
              const live = untrack(displayRows)[id];
              if (live) openRowMarketSource(live, source);
            }}
          />
        )}
      >
        <div
          class={['scan-queue', { 'intent-collection': isPriceOptionalIntent() }]}
          role="grid"
          aria-label="Scan queue"
          tabindex={0}
          ref={setQueueEl}
        >
          <div class="scan-row scan-row-head" role="row">
            <span
              role="columnheader"
              class="c-num"
              aria-sort={effectiveSort().field === 'order' ? (effectiveSort().dir === 'asc' ? 'ascending' : 'descending') : 'none'}
            >
              <Show when={!closed() && list().length}>
                <input
                  type="checkbox"
                  class="scan-head-check"
                  aria-label="Select every row"
                  checked={list().length > 0 && list().every((row) => picked().has(row.id))}
                  prop:indeterminate={picked().size > 0 && !list().every((row) => picked().has(row.id))}
                  onChange={(event) => setPicked(event.currentTarget.checked ? new Set(list().map((row) => row.id)) : new Set())}
                />
              </Show>
              <button
                type="button"
                class={['scan-sort-btn', { 'is-sorted': effectiveSort().field === 'order' }]}
                onClick={() => toggleColumnSort('order')}
                title="Sort by scan order (#)"
              >
                <span>#</span>
                <Show when={effectiveSort().field === 'order'}>
                  <span class="scan-sort-arrow" aria-hidden="true">{effectiveSort().dir === 'asc' ? '▲' : '▼'}</span>
                </Show>
              </button>
            </span>
            <span
              role="columnheader"
              class="c-card-head"
              aria-sort={effectiveSort().field === 'card' ? (effectiveSort().dir === 'asc' ? 'ascending' : 'descending') : 'none'}
            >
              <button
                type="button"
                class={['scan-sort-btn', 'is-left', { 'is-sorted': effectiveSort().field === 'card' }]}
                onClick={() => toggleColumnSort('card')}
                title="Sort by card name"
              >
                <span>Card</span>
                <Show when={effectiveSort().field === 'card'}>
                  <span class="scan-sort-arrow" aria-hidden="true">{effectiveSort().dir === 'asc' ? '▲' : '▼'}</span>
                </Show>
              </button>
            </span>
            <span
              role="columnheader"
              aria-sort={effectiveSort().field === 'language' ? (effectiveSort().dir === 'asc' ? 'ascending' : 'descending') : 'none'}
            >
              <button
                type="button"
                class={['scan-sort-btn', { 'is-sorted': effectiveSort().field === 'language' }]}
                onClick={() => toggleColumnSort('language')}
                title="Sort by language"
              >
                <span>Lang</span>
                <Show when={effectiveSort().field === 'language'}>
                  <span class="scan-sort-arrow" aria-hidden="true">{effectiveSort().dir === 'asc' ? '▲' : '▼'}</span>
                </Show>
              </button>
            </span>
            <span
              role="columnheader"
              aria-sort={effectiveSort().field === 'condition' ? (effectiveSort().dir === 'asc' ? 'ascending' : 'descending') : 'none'}
            >
              <button
                type="button"
                class={['scan-sort-btn', { 'is-sorted': effectiveSort().field === 'condition' }]}
                onClick={() => toggleColumnSort('condition')}
                title="Sort by condition (NM → Poor)"
              >
                <span>Cond</span>
                <Show when={effectiveSort().field === 'condition'}>
                  <span class="scan-sort-arrow" aria-hidden="true">{effectiveSort().dir === 'asc' ? '▲' : '▼'}</span>
                </Show>
              </button>
            </span>
            <span
              role="columnheader"
              aria-sort={effectiveSort().field === 'finish' ? (effectiveSort().dir === 'asc' ? 'ascending' : 'descending') : 'none'}
            >
              <button
                type="button"
                class={['scan-sort-btn', { 'is-sorted': effectiveSort().field === 'finish' }]}
                onClick={() => toggleColumnSort('finish')}
                title="Sort by finish"
              >
                <span>Rarity</span>
                <Show when={effectiveSort().field === 'finish'}>
                  <span class="scan-sort-arrow" aria-hidden="true">{effectiveSort().dir === 'asc' ? '▲' : '▼'}</span>
                </Show>
              </button>
            </span>
            <span
              role="columnheader"
              aria-sort={effectiveSort().field === 'flags' ? (effectiveSort().dir === 'asc' ? 'ascending' : 'descending') : 'none'}
            >
              <button
                type="button"
                class={['scan-sort-btn', { 'is-sorted': effectiveSort().field === 'flags' }]}
                onClick={() => toggleColumnSort('flags')}
                title="Sort by flags (1st Ed. / Signed / Altered)"
              >
                <span>Flags</span>
                <Show when={effectiveSort().field === 'flags'}>
                  <span class="scan-sort-arrow" aria-hidden="true">{effectiveSort().dir === 'asc' ? '▲' : '▼'}</span>
                </Show>
              </button>
            </span>
            <span
              role="columnheader"
              aria-sort={effectiveSort().field === 'location' ? (effectiveSort().dir === 'asc' ? 'ascending' : 'descending') : 'none'}
            >
              <button
                type="button"
                class={['scan-sort-btn', { 'is-sorted': effectiveSort().field === 'location' }]}
                onClick={() => toggleColumnSort('location')}
                title="Sort by location & slot"
              >
                <span>Location</span>
                <Show when={effectiveSort().field === 'location'}>
                  <span class="scan-sort-arrow" aria-hidden="true">{effectiveSort().dir === 'asc' ? '▲' : '▼'}</span>
                </Show>
              </button>
            </span>
            <span
              role="columnheader"
              aria-sort={effectiveSort().field === 'quantity' ? (effectiveSort().dir === 'asc' ? 'ascending' : 'descending') : 'none'}
            >
              <button
                type="button"
                class={['scan-sort-btn', { 'is-sorted': effectiveSort().field === 'quantity' }]}
                onClick={() => toggleColumnSort('quantity')}
                title="Sort by quantity"
              >
                <span>Qty</span>
                <Show when={effectiveSort().field === 'quantity'}>
                  <span class="scan-sort-arrow" aria-hidden="true">{effectiveSort().dir === 'asc' ? '▲' : '▼'}</span>
                </Show>
              </button>
            </span>
            <Show when={submitIntent() === 'list'}>
              <span
                role="columnheader"
                aria-sort={effectiveSort().field === 'price' ? (effectiveSort().dir === 'asc' ? 'ascending' : 'descending') : 'none'}
              >
                <button
                  type="button"
                  class={['scan-sort-btn', { 'is-sorted': effectiveSort().field === 'price' || effectiveSort().field === 'unpriced' }]}
                  onClick={() => toggleColumnSort('price')}
                  title="Sort by price (click again to put unpriced cards first)"
                >
                  <span>Price · {priceCurrency()}</span>
                  <Show when={effectiveSort().field === 'price' || effectiveSort().field === 'unpriced'}>
                    <span class="scan-sort-arrow" aria-hidden="true">{effectiveSort().dir === 'asc' ? '▲' : '▼'}</span>
                  </Show>
                </button>
              </span>
            </Show>
            <span role="columnheader" class="c-remove" aria-label="Remove all">
              <Show when={!closed() && list().length > 0}>
                <button
                  type="button"
                  class="scan-remove scan-remove-all"
                  tabindex={-1}
                  disabled={removingAll()}
                  title={queueFilterOn()
                    ? `Remove all ${list().length} filtered rows`
                    : `Remove all ${list().length} rows`}
                  aria-label={queueFilterOn()
                    ? `Remove all ${list().length} filtered rows`
                    : `Remove all ${list().length} rows`}
                  onClick={() => setConfirmRemoveAll(true)}
                >
                  ×
                </button>
              </Show>
            </span>
          </div>
          <Show when={list().length === 0}>
            <p class="scan-empty">
              {queueEmptyText()}
              <Show when={queueFilterOn() && storageList().length > 0}>
                {' '}
                <button
                  type="button"
                  class="linkish"
                  onClick={() => {
                    chooseConditionFilter([]);
                    setBatchQuery('');
                  }}
                >
                  Clear filters
                </button>
              </Show>
            </p>
          </Show>
          <For each={list()} keyed={(row) => row.id}>
            {(row) => (
              <QueueRow
                boxes={knownBoxes()}
                row={row()}
                index={rowNumbers().get(row().id)}
                focused={row().id === focusId()}
                selected={selection().has(row().id)}
                problem={problems()[row().id] || row().cardtraderError || rowProblem(row(), { intent: submitIntent(), priced: rowPriced })}
                priceOnLoad={rowPriced(row())}
                picked={picked().has(row().id)}
                onTogglePick={!closed() ? (opts) => togglePicked(row().id, opts) : undefined}
                pricingChip={submitIntent() === 'list' ? rowPricingChip(row(), defaults(), pricingData(), pricingCtx()) : null}
                marketRef={accountSilver() && submitIntent() === 'list' ? marketRefForRow(row(), defaults(), pricingData()) : null}
                priceReason={pricingReasons()[row().id] || ''}
                priceFallback={accountSilver() && submitIntent() === 'list' ? priceFallbackForRow(row()) : null}
                onPickFallback={(pricePkn) => applyPriceFallback(row().id, pricePkn)}
                onPricingChip={() => setPricingFor([row().id])}
                onOpenMarket={() => openRowMarket(row())}
                onOpenMarketSource={(source) => openRowMarketSource(row(), source)}
                image={images()[row().id]}
                closed={closed()}
                hidePrice={isPriceOptionalIntent()}
                priceCurrency={priceCurrency()}
                slot={rowSlots().get(row().id)}
                replacing={replaceFor() === row().id}
                preferredLanguage={defaults().language}
                remapTried={remapTried}
                onPriceEdited={(rowId) => {
                  const live = untrack(displayRows)[rowId];
                  if (live) priceTouched.set(rowId, facetSignature(live));
                }}
                onPriceEmptied={restoreDefaultPrice}
                onFocus={(event) => rowFocus(event, row().id)}
                onPatch={(changes) => patchRows([row().id], changes)}
                onPick={(cardId, printing) => { markPick(row(), cardId); patchRows([row().id], { cardId }, { label: 'Printing', printing }); }}
                onOpenPhotos={() => setPhotoModalRowId(row().id)}
                onOpenComment={() => setCommentModalRowId(row().id)}
                onRemove={() => removeRows([row().id])}
                onReplaceDone={() => {
                  setReplaceFor('');
                  queueEl?.focus();
                }}
              />
            )}
          </For>
        </div>
      </Show>

      <div class="scan-toasts" aria-live="polite">
        <For each={toasts()}>
          {(toast) => (
            <div class="scan-toast">
              <span>{toast.text}</span>
              <Show
                when={toast.itemId}
                fallback={(
                  <Show when={toast.run}>
                    <button type="button" onClick={toast.run}>{toast.action}</button>
                  </Show>
                )}
              >
                <button type="button" onClick={() => runApi((t) => scanApi.unmerge(t, toast.itemId, batch()?.id))}>Undo</button>
              </Show>
            </div>
          )}
        </For>
      </div>

      <Show when={photoModalRowId() && displayRows()[photoModalRowId()]}>
        {(row) => (
          <RowPhotosModal
            row={row()}
            preview={props.preview}
            onSave={(photoUrls) => patchRows([row().id], { photoUrls }, { label: 'Photos' })}
            onClose={() => setPhotoModalRowId('')}
          />
        )}
      </Show>

      <Show when={commentModalRowId() && displayRows()[commentModalRowId()]}>
        {(row) => (
          <RowCommentModal
            row={row()}
            onSave={(sellerComment) => patchRows([row().id], { sellerComment }, { label: 'Comment' })}
            onClose={() => setCommentModalRowId('')}
          />
        )}
      </Show>

      <Show when={confirmRemoveAll()}>
        {(() => {
          let modalEl;
          useDialogFocusTrap(confirmRemoveAll, () => modalEl, () => setConfirmRemoveAll(false));
          return (
        <div class="scan-modal" role="dialog" aria-modal="true" aria-label="Remove all cards" ref={(el) => { modalEl = el; }}>
          <div class="scan-modal-box">
            <h2>
              Remove all {list().length} {queueFilterOn() ? 'filtered ' : ''}{list().length === 1 ? 'row' : 'rows'}?
            </h2>
            <p>
              This removes {list().reduce((sum, r) => sum + (Number(r.quantity) || 1), 0)} {list().reduce((sum, r) => sum + (Number(r.quantity) || 1), 0) === 1 ? 'card' : 'cards'} from this batch. You can undo this right away.
            </p>
            <div class="scan-modal-actions">
              <button type="button" class="btn ghost" onClick={() => setConfirmRemoveAll(false)} disabled={removingAll()}>
                Cancel (Esc)
              </button>
              <AutoFocusButton class="btn scan-danger" onClick={removeAllVisible} disabled={removingAll()}>
                {removingAll() ? 'Removing…' : `Remove all (${list().length})`}
              </AutoFocusButton>
            </div>
          </div>
        </div>
          );
        })()}
      </Show>

      <Show when={confirmOpen()}>
        {(() => {
          let modalEl;
          useDialogFocusTrap(confirmOpen, () => modalEl, () => setConfirmOpen(false));
          return (
        <div class="scan-modal" role="dialog" aria-modal="true" aria-label="Add to inventory" ref={(el) => { modalEl = el; }}>
          <div class="scan-modal-box">
            <h2>{submitLabel(counts(), { intent: submitIntent(), targets: pendingTargets })}?</h2>
            <p>{confirmCopy()}</p>
            <Show when={submitting()}>
              <div class="scan-submit-progress" role="status" aria-live="polite">
                <div class="scan-submit-progress-label">
                  {pendingTargets?.cardtrader
                    ? `Creating ${counts().rows} Pokoin listings & queueing CardTrader…`
                    : `Saving ${counts().rows} ${counts().rows === 1 ? 'listing' : 'listings'}…`}
                </div>
                <div class="scan-submit-progress-track">
                  <div class="scan-submit-progress-bar" />
                </div>
              </div>
            </Show>
            <div class="scan-modal-actions">
              <button type="button" class="btn ghost" onClick={() => setConfirmOpen(false)} disabled={submitting()}>Cancel (Esc)</button>
              <AutoFocusButton class="btn" onClick={() => submit(pendingTargets)} disabled={submitting()}>
                {submitting() ? 'Adding…' : 'Add (Enter)'}
              </AutoFocusButton>
            </div>
          </div>
        </div>
          );
        })()}
      </Show>

      <Show when={pendingDefaults()}>
        {(held) => {
          const patch = held().patch;
          const cards = heldCardCount();
          const plan = applyToAllEdits(activeRows(), patch);
          const editIds = new Set(plan.edits.map((e) => e.itemId));
          const affectedCards = activeRows()
            .filter((row) => editIds.has(row.id))
            .reduce((sum, row) => sum + (Number(row.quantity) || 1), 0);
          const replacedSummary = Object.keys(patch)
            .filter((key) => BATCH_ROW_FIELDS.includes(key) && FIELD_NAME[key])
            .map((key) => {
              const vals = [...new Set(
                plan.undo
                  .filter((u) => Object.prototype.hasOwnProperty.call(u.patch, key))
                  .map((u) => defaultsValueText(u.patch[key])),
              )];
              return vals.length ? `${FIELD_NAME[key]} (${vals.slice(0, 6).join(', ')})` : '';
            })
            .filter(Boolean);
          let modalEl;
          useDialogFocusTrap(() => Boolean(pendingDefaults()), () => modalEl, () => cancelDefaults());
          return (
            <div class="scan-modal" role="dialog" aria-modal="true" aria-label="Change batch defaults?" ref={(el) => { modalEl = el; }}>
              <div class="scan-modal-box">
                <h2>Change batch defaults?</h2>
                <p>
                  You have {cards} {cards === 1 ? 'card' : 'cards'} in your current batch.
                  How would you like to apply the new defaults?
                </p>
                <For each={heldChanges(patch)}>
                  {(line) => <p class="scan-sub">{line}</p>}
                </For>
                <label class="scan-modal-remember">
                  <input
                    type="checkbox"
                    checked={rememberDefaultsChoice()}
                    onChange={(e) => setRememberDefaultsChoice(e.currentTarget.checked)}
                  />
                  <span>Remember this choice</span>
                </label>
                <div class="scan-modal-actions is-stacked">
                  <AutoFocusButton class="btn scan-modal-choice is-primary" onClick={() => chooseDefaultsNewOnly()} disabled={submitting()}>
                    <span>Apply to newly added cards only</span>
                    <span class="scan-modal-badge">Recommended</span>
                  </AutoFocusButton>
                  <Show when={affectedCards > 0}>
                    <div class="scan-modal-choice-group">
                      <button
                        type="button"
                        class={['btn ghost scan-modal-choice is-overwrite', { 'is-armed': confirmOverwriteAll() }]}
                        onClick={() => (confirmOverwriteAll() ? chooseDefaultsAll() : setConfirmOverwriteAll(true))}
                        disabled={submitting()}
                      >
                        {confirmOverwriteAll()
                          ? `Confirm: overwrite ${heldFieldNames(patch).join(', ')} on ${affectedCards} ${affectedCards === 1 ? 'card' : 'cards'}`
                          : `Overwrite ${affectedCards} existing ${affectedCards === 1 ? 'card' : 'cards'} in this batch…`}
                      </button>
                      <p class="scan-modal-hint">
                        {confirmOverwriteAll()
                          ? `Click again to replace ${replacedSummary.join('; ')} on ${affectedCards} ${affectedCards === 1 ? 'card' : 'cards'}. You can undo this.`
                          : `Replaces ${replacedSummary.join('; ')} on ${affectedCards} ${affectedCards === 1 ? 'card' : 'cards'} (requires confirmation).`}
                      </p>
                    </div>
                  </Show>
                  <Show when={!closed() && counts().ready}>
                    <button type="button" class="btn ghost scan-modal-choice" onClick={() => chooseDefaultsSubmitAndNew()} disabled={submitting()}>
                      {submitting() ? 'Adding…' : 'Submit current batch & start new'}
                    </button>
                  </Show>
                  <button type="button" class="btn ghost scan-modal-choice is-cancel" onClick={cancelDefaults} disabled={submitting()}>Cancel (Esc)</button>
                </div>
              </div>
            </div>
          );
        }}
      </Show>

      <Show when={pricingProgress()}>
        <div class="scan-progress-dock">
          <PricerProgressBar progress={pricingProgress()} compact />
        </div>
      </Show>

      <Show when={helpOpen()}><HelpOverlay onClose={() => setHelpOpen(false)} /></Show>

      <Show when={perfOn()}><PerfPanel now={now()} /></Show>
    </div>
    </Show>
  );
}

/**
 * A submit CardTrader only partly took: the cards Pokoin listed, and the ones
 * CardTrader refused by name — five of them, then "…" for the rest.
 */
function cardtraderRefusalLine(errors, rows) {
  const refused = Array.isArray(errors) ? errors : [];
  if (!refused.length) return 'Listed on Pokoin; CardTrader push had errors.';
  const names = refused.slice(0, 5).map((entry) => {
    const row = rows.find((item) => item.id === entry?.itemId);
    return row?.cardName || 'a card';
  });
  const tail = refused.length > 5 ? ', …' : '';
  const count = refused.length === 1 ? 'card' : 'cards';
  return `Listed on Pokoin; CardTrader refused ${refused.length} ${count}: ${names.join(', ')}${tail}`;
}

/**
 * The card fields a defaults change is asked about. The box is not one of them:
 * it is typed while the phone is scanning and a scan applies it, so a dialog
 * there would stop the scanner. A patch that only carries the box goes straight
 * to the new cards, and a patch that carries the box and one of these still
 * offers the box to the cards already in the batch.
 */
const DEFAULTS_HOLD_FIELDS = ['language', 'condition', 'foilState', 'firstEdition', 'signed', 'altered'];

/** /inventory/scan and /dashboard/scan; `?scanPreview` on dev / localhost is the fixture layout. */
export default function ScanDesk() {
  const location = useLocation();
  const [params] = useSearchParams();
  usePageTitle('Scan · Pokoin');
  return (
    <Show
      when={untrack(() => allowScanPreview(params))}
      fallback={(
        <RequireSignIn
          to={`/auth?from=${encodeURIComponent(location.pathname || '/inventory/scan')}`}
          wait={<ScanDeskSkeleton rail={<StockNav railOnly />} />}
        >
          <ScanDeskDesk />
        </RequireSignIn>
      )}
    >
      <ScanDeskDesk preview />
    </Show>
  );
}
