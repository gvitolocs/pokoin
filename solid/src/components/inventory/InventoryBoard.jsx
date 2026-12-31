import { createEffect, createMemo, createSignal, For, Match, Show, Switch, untrack } from 'solid-js';
import { Portal } from '@solidjs/web';
import { bulkUpdateListings, cancelListing, fetchPriceChecksByGame, imageSrc } from '@market/api.js';
import { hasCardmarketGame } from '@market/identity.js';
import {
  filterInventoryRows,
  gamesOf,
  rowMarketplaceGame,
  groupInventoryStacks,
  groupInventoryTitles,
  INVENTORY_SORTS,
  inventoryFacets,
  inventoryListingHref,
  inventoryRowDate,
  listingBox,
  rowLocationText,
  sortInventoryRows,
  summarizeLiveInventory,
  sumInventoryValuePkn,
} from '@market/inventory-listings.js';
import { gridZoomStyle, readGridZoom, writeGridZoom } from '@market/grid-zoom.js';
import { GAMES, game } from '@market/game.js';
import { leftGroupLine } from '@market/pricing-group-note.js';
import {
  buildBulkEditPatch,
  bulkEditSummaryLine,
  bulkEditTargets,
  bulkFailureLine,
  bulkPatchChunkSize,
  cardtraderBulkLine,
  cardtraderLinked,
  dropsUnsavedEdits,
  LISTING_MAX_COPIES,
  listingRowNode,
  selectionFieldSummary,
} from '@market/listing-row-edit.js';
import { localizeStrategyName, strategyZeroOnly } from '@market/pricer.js';
import { describeOrigins, findCrossSourceDuplicates, listingOrigin, originFacets, originLabel } from '@market/inventory-origin.js';
import {
  gamePrices, inventoryMarketLabel, inventoryMarketValue, inventoryStrategyValue, marketAmountLabel, priceCheckGroups,
} from '@market/inventory-price.js';
import { conditionChipSrc, conditionShort, conditionTone, listingLanguageFlag } from '@market/listing-meta.js';
import { countByConditionGrade, normalizeConditionGrade, normalizeConditionSelection } from '@market/condition-filter.js';
import ConditionFilter from '../ConditionFilter.jsx';
import ScanImage from '../ScanImage.jsx';
import { accountSilver } from '../../stores/account.js';
import { registerBandTarget } from '../../lib/select-band.js';
import { authUser, getBearer } from '../../stores/auth.js';
import { authSession } from '../../stores/session.js';
import ListingEditDrawer from './ListingEditDrawer.jsx';
import LocationFilter from './LocationFilter.jsx';
import { Alert } from '../Desk.jsx';
import NewGroupForm from '../pricer/NewGroupForm.jsx';
import PricerPopup from '../pricer/PricerPopup.jsx';
import {
  ArrowRightIcon,
  ConditionIcon,
  FilterIcon,
  FlagIcon,
  LanguageIcon,
  LocationIcon,
  OneWayIcon,
  QuantityIcon,
  SparkleIcon,
  StatusIcon,
  TagIcon,
} from '../pricer/icons.jsx';
import BuySellIcon from '../buysell/BuySellIcon.jsx';
import { placeMenu } from '../../pages/scan-desk/pickers.jsx';
import { cardtraderLinkDirection, ensureCardtraderStatus } from '../../stores/cardtrader-status.js';
import {
  allSelected,
  groupFilter,
  moveResultLine,
  movePlan,
  NO_GROUP,
  removeResultLine,
  selectionState,
  selectRows,
  toggleSelected,
} from '../pricer/pricer-ui.js';
import { memoPrices, rememberPrices } from './price-memo.js';
import { memoizeByRows } from '../../lib/derived-cache.js';
import RowThumb from './RowThumb.jsx';
import GridZoomControl from '../GridZoomControl.jsx';
import { openCardMarketSource } from '../../pages/scan-desk/market-link.js';
import { createViewMorph } from '../../lib/view-morph.js';

// A tab switch rebuilds the board over the same book; these four walks of all
// 1,500 rows are pure functions of it, so the second visit reuses the first.
const facetsOf = memoizeByRows(inventoryFacets);
const originsOf = memoizeByRows(originFacets);
const duplicatesOf = memoizeByRows(findCrossSourceDuplicates);
const summaryOf = memoizeByRows(summarizeLiveInventory);

const STATUS_CHIPS = [
  { id: '', label: 'All' },
  { id: 'active', label: 'Live' },
  { id: 'paused', label: 'Paused' },
];

// Normal market price references for the comparison dropdown.
// TCGplayer retains its source USD quotes separately from PKN asks.
const STRATEGY_PREFIX = 'strategy:';

const MARKET_PRICE_OPTIONS = [
  { id: 'pokoin', label: 'Pokoin', short: 'Pokoin' },
  { id: 'cardtrader', label: 'CardTrader (all)', short: 'CardTrader' },
  { id: 'cardtraderzeroall', label: 'CardTrader Zero (all)', short: 'CT Zero · all' },
  { id: 'cardtraderzeropro', label: 'CardTrader Zero (pro)', short: 'CT Zero · pro' },
  { id: 'cardtraderzeronormal', label: 'CardTrader Zero (normal)', short: 'CT Zero · normal' },
  { id: 'cardmarket', label: 'Cardmarket (guide)', short: 'CM · guide' },
  { id: 'cardmarketpro', label: 'Cardmarket (pro)', short: 'CM · pro' },
  { id: 'cardmarketprivate', label: 'Cardmarket (private)', short: 'CM · private' },
  { id: 'tcgplayer', label: 'TCGPlayer (USD)', short: 'TCGPlayer' },
];

const SORT_LABELS = {
  newest: 'Newest first',
  oldest: 'Oldest first',
  name: 'Name asc',
  'name-desc': 'Name desc',
  'collector-up': 'Collector No. asc',
  'collector-down': 'Collector No. desc',
  'rarity-up': 'Rarity asc',
  'rarity-down': 'Rarity desc',
  'release-up': 'Set release date asc',
  'release-down': 'Set release date desc',
  'price-up': 'Price asc',
  'price-down': 'Price desc',
  'diff-up': '% Difference asc',
  'diff-down': '% Difference desc',
  'location-up': 'Location name asc',
  'location-down': 'Location name desc',
  'condition-up': 'Condition NM → Poor',
  'condition-down': 'Condition Poor → NM',
  'qty-down': 'Qty high → low',
};

const BOARD_MODES = [['table', 'Table'], ['stacks', 'Stacks'], ['titles', 'Titles'], ['grid', 'Grid']];

/** One mode from the two older keys. Grid only applied when the table view was on. */
function readBoardMode() {
  let view = 'table';
  let layout = 'list';
  try {
    const stored = localStorage.getItem('pokoin.invView');
    if (stored === 'stacks' || stored === 'titles' || stored === 'table' || stored === 'grid') view = stored;
    if (localStorage.getItem('pokoin.invLayout') === 'grid') layout = 'grid';
  } catch (_) { /* private mode */ }
  if (view === 'grid' || (layout === 'grid' && view === 'table')) return 'grid';
  return view;
}

function writeBoardMode(next) {
  try {
    if (next === 'grid') {
      localStorage.setItem('pokoin.invLayout', 'grid');
      localStorage.setItem('pokoin.invView', 'table');
    } else {
      localStorage.setItem('pokoin.invLayout', 'list');
      localStorage.setItem('pokoin.invView', next);
    }
  } catch (_) { /* private mode */ }
}

/**
 * The price checks of the rows on screen, one per game: card ids are per game,
 * and a Riftbound or Magic card read from the Pokémon catalog has no comp.
 */
function priceRequest(source, rows) {
  const games = priceCheckGroups(rows, game().id);
  return { games, count: games.reduce((sum, group) => sum + group.items.length, 0), key: `${source}|${JSON.stringify(games)}` };
}

const qty = (row) => Math.max(0, Number(row?.quantityAvailable ?? row?.quantity_available ?? 0) || 0);
const paused = (row) => String(row?.status || '').toLowerCase() === 'paused';

/**
 * One market comp of a row. Both figures — the market price and the ask under
 * it — print in `props.currency`, the currency the row's own Price cell uses;
 * PKN is the unit they are stored in, not the one the seller reads.
 */
function MarketCell(props) {
  return (
    <Switch
      fallback={(
        <span class={['inv-mkt', { 'is-outlier': Boolean(props.value.outlier) }]} title={props.value.title}>
          {inventoryMarketLabel(props.value, props.currency)}
          {/* The CardTrader ask or strategy base comp beside the target/net. */}
          <Show when={props.value.askPkn}>
            <small class="inv-mkt-ask">
              {props.value.askPrefix || 'ask'} {marketAmountLabel(props.value.askPkn, props.currency)}
              <Show when={props.value.offers != null && props.value.offers <= 5}>
                {' '}· {props.value.offers} {props.value.offersLabel || 'pro'}
              </Show>
            </small>
          </Show>
          <Show when={props.value.outlier}>
            {(out) => (
              <small class="inv-mkt-warn">
                ⚠ {out().ratio}× CM ({marketAmountLabel(out().refPkn, props.currency)})
              </small>
            )}
          </Show>
        </span>
      )}
    >
      <Match when={props.pending}><span class="inv-mkt is-pending">…</span></Match>
      <Match when={props.value == null}><span class="inv-mkt is-none">—</span></Match>
    </Switch>
  );
}

function StatTile(props) {
  return (
    <div class={['inv-stat', props.tone ? `is-${props.tone}` : '']}>
      <strong>{props.value}</strong>
      <span>{props.label}</span>
    </div>
  );
}

function RowStatus(props) {
  return (
    <Show when={String(props.status || 'active').toLowerCase() === 'paused'} fallback={<span class="inv-status is-live">Live</span>}>
      <span class="inv-status is-paused">Paused</span>
    </Show>
  );
}

function CondChip(props) {
  return (
    <img
      class={`shop-cond is-${conditionTone(props.condition)}`}
      src={conditionChipSrc(props.condition)}
      alt={conditionShort(props.condition) || 'NM'}
      title={props.titled ? conditionShort(props.condition) || 'NM' : undefined}
      width={props.width || '34'}
      height={props.height || '24'}
      loading="lazy"
    />
  );
}

function EditIcon() {
  return (
    <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true">
      <path
        fill="currentColor"
        d="M3 17.25V21h3.75L17.81 9.94l-3.75-3.75L3 17.25zM20.71 7.04a1.003 1.003 0 0 0 0-1.42l-2.34-2.34a1.003 1.003 0 0 0-1.42 0l-1.83 1.83 3.75 3.75 1.84-1.82z"
      />
    </svg>
  );
}

function TrashIcon() {
  return (
    <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true">
      <path
        fill="currentColor"
        d="M6 19c0 1.1.9 2 2 2h8c1.1 0 2-.9 2-2V7H6v12zM19 4h-3.5l-1-1h-5l-1 1H5v2h14V4z"
      />
    </svg>
  );
}

/**
 * Edit and Delete for one listing. They sit beside the row's link, never
 * inside it: a button in an anchor is unclickable and unreachable by keyboard.
 */
function RowActions(props) {
  const name = () => props.row?.cardName || props.row?.name || 'listing';
  return (
    <span class={['inv-actions', props.class || ''].filter(Boolean).join(' ')}>
      <button
        type="button"
        class="icon-btn inv-edit"
        disabled={props.busy}
        aria-label={`Edit ${name()}`}
        title={`Edit ${name()}`}
        onClick={() => props.onEdit(props.row)}
      >
        <EditIcon />
      </button>
      <button
        type="button"
        class="icon-btn inv-del"
        disabled={props.busy}
        aria-label={`Delete ${name()}`}
        title={`Delete ${name()}`}
        onClick={() => props.onDelete(props.row)}
      >
        <TrashIcon />
      </button>
    </span>
  );
}

/**
 * Where the listing came from, plus the cross-channel duplicate warning.
 * Read-only: the seller decides what to do with a flagged pair.
 */function OriginTags(props) {
  const origin = () => listingOrigin(props.row);
  const dup = () => props.duplicates?.get(String(props.row?.id ?? ''));
  return (
    <span class="inv-tags">
      <span class={`inv-origin is-${origin()}`} title={`Listed from ${originLabel(origin())}`}>{originLabel(origin())}</span>
      <Show when={dup()}>
        {(entry) => (
          <span class="inv-dup" title={`Also listed from ${describeOrigins(entry().others)}`}>Possible duplicate</span>
        )}
      </Show>
    </span>
  );
}

/**
 * Storage-box link inside a table row anchor. Its own component, so the
 * nested anchor is inserted into the row after parsing, as React did.
 */
function ListingTile(props) {
  const row = () => props.row;
  const setName = () => String(row()?.setName || row()?.set_name || '').trim();
  const collector = () => String(row()?.collectorNumber || row()?.collector_number || '').trim();
  const loc = () => rowLocationText(row());
  const flag = () => listingLanguageFlag(row()?.language);
  const href = () => inventoryListingHref(row());
  const title = () => row()?.cardName || row()?.name || 'Listing';
  const rowGame = () => rowMarketplaceGame(row());
  const src = () => imageSrc({
    id: row()?.cardId || row()?.card_id,
    imageUrl: row()?.cardImageUrl || row()?.card_image_url || '',
    heroImageUrl: row()?.cardImageUrl || row()?.card_image_url || '',
  }, 'hero', rowGame());
  return (
    <>
      <div class="inv-tile-media">
        <Show when={props.showPick}>
          <label
            class="inv-tile-pick"
            onPointerDown={(event) => props.onPickPointerDown?.(event)}
            onClick={(event) => event.stopPropagation()}
          >
            <input
              type="checkbox"
              aria-label={`Select ${title()}`}
              checked={props.picked}
              onChange={() => props.onTogglePick?.()}
            />
          </label>
        </Show>
        <a class="inv-tile-art-link" href={href()} draggable="false">
          <ScanImage class="collection-tile-art" letterClass="collection-tile-art scan-letter" src={src()} label={title()} alt={title()} morphKey={String(row()?.id ?? '')} />
        </a>
      </div>
      <div class="inv-tile-info">
        <div class="inv-tile-main" data-morph-text="true">
          <a class="inv-tile-title-link" href={href()} draggable="false">
            <strong class="thread-title">{title()}</strong>
          </a>
          <span class="thread-meta">
            <Show when={props.showGameBadge || rowGame() !== 'pokemon'}>
              <span class="inv-game-chip">{GAMES[rowGame()]?.name || rowGame()}</span>
            </Show>
            {[setName(), collector() ? `#${collector()}` : ''].filter(Boolean).join(' · ')}
          </span>
          <span class="inv-tile-facets">
            <CondChip condition={row()?.condition} width="32" height="22" />
            <Show when={flag()}>
              {(f) => <img class="inv-flag" src={f().src} alt={f().code} title={f().code.toUpperCase()} width="16" height="16" loading="lazy" />}
            </Show>
            <span class="inv-tile-qty num">×{qty(row())}</span>
          </span>
          <Show when={loc()}><span class="inv-tile-loc" title={loc()}>{loc()}</span></Show>
          <span class="inv-tile-price-row">
            <span class="collection-tile-price">{props.formatPrice(row()?.pricePkn ?? row()?.price_pkn)}</span>
            <RowStatus status={row()?.status} />
          </span>
          <OriginTags row={row()} duplicates={props.duplicates} />
        </div>
        <div class="inv-tile-bar">
          <Show when={props.showSilver}>
            <span class="inv-tile-jumps">
              <Show when={hasCardmarketGame(rowMarketplaceGame(row()) || 'pokemon')}><button type="button" class="c-jump-pill is-cm" title="Open on Cardmarket" onClick={() => props.onOpenMarket?.('cardmarket')}>CM ↗</button></Show>
              <button type="button" class="c-jump-pill is-ct" title="Open on CardTrader" onClick={() => props.onOpenMarket?.('cardtrader')}>CT ↗</button>
            </span>
          </Show>
          <RowActions row={row()} class="inv-tile-actions" busy={props.busy} onEdit={props.onEdit} onDelete={props.onDelete} />
        </div>
      </div>
    </>
  );
}

const BULK_CONDITIONS = [
  ['keep', 'Keep'],
  ['NM', 'NM · Near Mint'],
  ['SP', 'SP · Slightly Played'],
  ['MP', 'MP · Moderately Played'],
  ['PL', 'PL · Played'],
  ['Poor', 'Poor'],
];

/** The narrowing's grades: the chip row above, without its Keep entry (Any is the empty value). */
const BULK_GRADES = BULK_CONDITIONS.filter(([value]) => value !== 'keep');

const BULK_LANGUAGES = [
  ['keep', 'Keep'],
  ['EN', 'English (EN)'],
  ['IT', 'Italian (IT)'],
  ['FR', 'French (FR)'],
  ['DE', 'German (DE)'],
  ['ES', 'Spanish (ES)'],
  ['JP', 'Japanese (JP)'],
  ['KO', 'Korean (KO)'],
  ['PT', 'Portuguese (PT)'],
  ['ZH', 'S-Chinese (ZH)'],
  ['ZH-TW', 'T-Chinese (ZH-TW)'],
  ['NL', 'Dutch (NL)'],
  ['PL', 'Polish (PL)'],
  ['RU', 'Russian (RU)'],
];

const BULK_FINISHES = [
  ['keep', 'Keep'],
  ['standard', 'Standard'],
  ['reverse', 'Reverse Holo'],
  ['foil', 'Foil'],
];

const BULK_FLAGS = [
  ['firstEdition', '1st Ed.'],
  ['signed', 'Signed'],
  ['altered', 'Altered'],
  ['sealed', 'Sealed'],
];

/** Fields whose current value the bar prints on their "Keep" control. */
const BULK_HELD_KEYS = ['condition', 'language', 'foilState', 'quantityAvailable', 'location', 'status'];

function emptyBulkEditForm() {
  return {
    status: 'keep',
    condition: 'keep',
    language: 'keep',
    foilState: 'keep',
    locationMode: 'keep',
    location: '',
    quantity: '',
    firstEdition: 'keep',
    signed: 'keep',
    altered: 'keep',
    sealed: 'keep',
    commentMode: 'keep',
    sellerComment: '',
  };
}

/** The selection holds one value, or the rows disagree. */
function BulkHeld(props) {
  return (
    <Show when={props.info.mixed} fallback={(
      <Show when={props.info.value}><em class="inv-bulk-held">{props.info.value}</em></Show>
    )}>
      <em class="inv-bulk-mixed">Mixed</em>
    </Show>
  );
}

/**
 * The board's selection: "N selected", select every filtered listing, take
 * them out of their group, move them into one ("Add to group ▾" menu with a
 * New group mini-form; moving takes a card out of its old group), edit every
 * listing field in place, delete them all at once, or price them.
 *
 * The bulk fields live here, not in a pop-over: the staged patch, the condition
 * narrowing and the CardTrader sentence all sit on the bar itself, so the seller
 * sees what will change before pressing Apply.
 */
function SelectionBar(props) {
  const pricing = props.pricing;
  const bulk = props.bulk;
  const form = bulk.form;
  const [menuOpen, setMenuOpen] = createSignal(false);
  const [moreOpen, setMoreOpen] = createSignal(false);
  const [moreBox, setMoreBox] = createSignal(null);
  const [busy, setBusy] = createSignal(false);
  const [busyMode, setBusyMode] = createSignal('');
  const [busyLabel, setBusyLabel] = createSignal('');
  let wrap;
  let moreAnchor;
  let moreMenu;
  const ids = () => [...props.selected];
  const count = () => props.selected.size;
  const inGroup = () => ids().some((id) => pricing.memberships().has(id));
  const strategyName = (id) => localizeStrategyName(pricing.strategies().find((entry) => entry.id === id)?.name, pricing.currencyCtx()) || 'No strategy';
  const setField = (key, value) => bulk.setField(key, value);
  const stagedCount = () => Object.keys(bulk.patch()).length;
  const targetCount = () => bulk.targetIds().length;
  const moreStaged = () => BULK_FLAGS.filter(([key]) => form()[key] !== 'keep').length
    + (form().commentMode === 'keep' ? 0 : 1);
  // What CardTrader learns is said about the listings the write really touches.
  const ctTargets = createMemo(() => {
    const targets = new Set(bulk.targetIds());
    return (props.selectedRows || []).filter((row) => targets.has(String(row?.id ?? '')));
  });
  const ctLine = createMemo(() => cardtraderBulkLine({
    direction: bulk.direction(),
    rows: ctTargets(),
    patch: bulk.patch(),
  }));

  // Outside clicks close whichever menu is open.
  createEffect(menuOpen, (open) => {
    if (!open) return undefined;
    const onDown = (event) => {
      if (wrap && !wrap.contains(event.target)) setMenuOpen(false);
    };
    document.addEventListener('pointerdown', onDown);
    return () => document.removeEventListener('pointerdown', onDown);
  });

  createEffect(moreOpen, (open) => {
    if (!open) return undefined;
    const raf = requestAnimationFrame(() => {
      moreMenu?.querySelector('select, input, button')?.focus();
    });
    const onDown = (event) => {
      if (moreAnchor?.contains(event.target) || moreMenu?.contains(event.target)) return;
      setMoreOpen(false);
    };
    const onKey = (event) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      setMoreOpen(false);
    };
    const close = () => setMoreOpen(false);
    document.addEventListener('pointerdown', onDown, true);
    document.addEventListener('keydown', onKey, true);
    window.addEventListener('resize', close);
    window.addEventListener('scroll', close, true);
    return () => {
      cancelAnimationFrame(raf);
      document.removeEventListener('pointerdown', onDown, true);
      document.removeEventListener('keydown', onKey, true);
      window.removeEventListener('resize', close);
      window.removeEventListener('scroll', close, true);
      // The menu is a portal: closing it by any way — click, Escape, scroll, a
      // resize — removes the node holding the focus, so hand it back to the button.
      if (document.activeElement !== moreAnchor) moreAnchor?.focus();
    };
  });

  function toggleMore() {
    if (busy()) return;
    if (moreOpen()) {
      setMoreOpen(false);
      return;
    }
    setMenuOpen(false);
    setMoreBox(placeMenu(moreAnchor, 250, 320));
    setMoreOpen(true);
  }

  async function run(action, mode = '', label = '') {
    setBusy(true);
    setBusyMode(mode);
    setBusyLabel(label);
    props.onError('');
    try {
      const outcome = await action((done, total) => {
        if (total > 0 && label) setBusyLabel(`${label} ${done}/${total}…`);
      });
      setMenuOpen(false);
      setMoreOpen(false);
      if (typeof outcome === 'string') {
        if (outcome) props.onDone(outcome);
      } else if (outcome && typeof outcome === 'object') {
        if (outcome.errorLine) props.onError(outcome.errorLine);
        props.onDone(outcome.line || '', outcome.failedIds || []);
      }
    } catch (err) {
      props.onError(err.message || 'Could not update the selected listings.');
    } finally {
      setBusy(false);
      setBusyMode('');
      setBusyLabel('');
    }
  }

  const moveTo = (group) => run(async () => {
    const plan = movePlan(ids(), pricing.memberships(), group.id);
    const groups = pricing.groups();
    await pricing.saveGroup({ groupId: group.id, add: ids() });
    return moveResultLine(plan, groups, group.name);
  });

  const createWith = (input) => run(async () => {
    const plan = movePlan(ids(), pricing.memberships(), '');
    const groups = pricing.groups();
    await pricing.saveGroup({ group: input, add: ids() });
    return moveResultLine(plan, groups, input.name);
  }, 'create', 'Creating');

  const removeAll = () => run(async () => {
    const answer = await pricing.saveGroup({ remove: ids() });
    return removeResultLine(answer.removed ?? count());
  });

  const applyBulkEdit = () => {
    const patch = bulk.patch();
    const targets = bulk.targetIds();
    if (!Object.keys(patch).length || !targets.length) return;
    void run(async (onProgress) => {
      const result = await props.onBulkEdit(targets, patch, onProgress);
      // Keep the staged fields when some listings failed: they stay selected,
      // so retrying the write is one click.
      if (!result?.failedIds?.length) bulk.reset();
      return result;
    }, 'edit', 'Saving');
  };

  const deleteAllSelected = () => {
    const n = count();
    if (!n) return;
    const line = cardtraderBulkLine({
      direction: bulk.direction(),
      rows: props.selectedRows || [],
      action: 'delete',
    });
    const extra = line.text ? ` ${line.text}` : '';
    if (!window.confirm(`Remove ${n} ${n === 1 ? 'listing' : 'listings'} from your shop?${extra}`)) return;
    void run((onProgress) => props.onBulkDelete(ids(), onProgress), 'delete', 'Removing');
  };

  const none = () => count() === 0;
  const bulkHeld = (key) => bulk.summary(key);
  const num = (value) => Number(value || 0).toLocaleString('en-US');
  return (
    <div class={['inv-selbar', { 'is-empty': none() }]} role="region" aria-label="Selected listings">
      <div class="inv-selbar-line">
        <strong class="inv-selbar-count">{count()} selected</strong>
        <Show when={props.formatPrice && !none()}>
          <span class="inv-selbar-val" aria-label="Selected and filtered value">
            <span class="inv-val-pill is-selected">{props.formatPrice(props.selectedPkn)}</span>
            <Show when={props.filteredPkn > 0}>
              <span class="inv-val-of">/ {props.formatPrice(props.filteredPkn)} shown</span>
            </Show>
          </span>
        </Show>
        <Show when={props.filtered.length > 0 && !allSelected(props.selected, props.filtered)}>
          <button type="button" class="btn ghost" onClick={() => props.onSelectAll()}>
            Select all {num(props.filtered.length)}
          </button>
        </Show>
        <button type="button" class="btn ghost" disabled={none() || busy()} onClick={() => props.onClear()}>Clear</button>
        <button type="button" class="btn ghost" disabled={none() || busy() || !inGroup()} onClick={removeAll}>Remove from group</button>
        <div
          class="pricer-menu-wrap"
          ref={(node) => { wrap = node; }}
          onKeyDown={(event) => {
            if (event.key === 'Escape') setMenuOpen(false);
          }}
        >
          <button
            type="button"
            class="btn ghost"
            aria-haspopup="true"
            aria-expanded={String(menuOpen())}
            disabled={none() || busy()}
            onClick={() => {
              setMoreOpen(false);
              setMenuOpen(!menuOpen());
            }}
          >
            Add to group ▾
          </button>
          <Show when={menuOpen()}>
            <div class="pricer-menu">
              <p class="pricer-menu-head">Move {count()} {count() === 1 ? 'card' : 'cards'} to…</p>
              <Show when={pricing.groups().length}>
                <div role="menu" aria-label="Pricing groups">
                  <For each={pricing.groups()} keyed={(group) => group.id}>
                    {(group) => (
                      <button type="button" role="menuitem" class="pricer-menu-item" disabled={busy()} onClick={() => moveTo(group())}>
                        <strong>{group().name}</strong> · {strategyName(group().strategyId)}
                      </button>
                    )}
                  </For>
                </div>
              </Show>
              <Show
                when={pricing.strategies().length}
                fallback={(
                  <p class="mypokoin-help">
                    A group needs a strategy: make one in <a href={props.pricerHref}>Pricer → Strategies</a> first.
                  </p>
                )}
              >
                <NewGroupForm
                  class="pricer-menu-form"
                  idPrefix="board-new-group"
                  ctx={pricing.currencyCtx()}
                  groups={pricing.groups()}
                  strategies={pricing.strategies()}
                  onCreate={createWith}
                />
              </Show>
              <p class="pricer-hint">A card is in at most one group; moving it takes it out of the old one.</p>
            </div>
          </Show>
        </div>
        <button
          type="button"
          class="btn ghost inv-bulk-del-btn"
          disabled={none() || busy()}
          title={`Delete ${count()} selected ${count() === 1 ? 'listing' : 'listings'}`}
          onClick={deleteAllSelected}
        >
          <TrashIcon /> {busyMode() === 'delete' ? (busyLabel() || 'Removing…') : 'Delete selected'}
        </button>
        <button
          type="button"
          class="btn pricer-price-btn"
          disabled={none() || busy() || !props.onPrice}
          title={props.onPrice ? undefined : 'Pokoin Silver required to run pricing strategies'}
          onClick={() => props.onPrice?.()}
        >
          <TagIcon size={16} /> Price selected
        </button>
      </div>
      <Show when={!none()}>
        <div class="inv-selbar-line inv-bulk-fields">
          <div class={['inv-bulk-field is-cond', { 'is-staged': form().condition !== 'keep' }]}>
            <span class="inv-bulk-label"><ConditionIcon size={13} /> Cond <BulkHeld info={bulkHeld('condition')} /></span>
            <div class="inv-bulk-cond" role="group" aria-label={`Condition for the ${count()} selected listings`}>
              <For each={BULK_CONDITIONS}>
                {([value, label]) => (
                  <button
                    type="button"
                    class={['inv-bulk-cond-btn', value === 'keep' ? 'is-keep' : 'is-chip']}
                    aria-pressed={String(form().condition === value)}
                    disabled={busy()}
                    title={value === 'keep' ? 'Leave the condition as each listing has it' : `${label}: set every narrowed listing to this grade`}
                    onClick={() => setField('condition', value)}
                  >
                    <Show when={value === 'keep'} fallback={<CondChip condition={value} width="30" height="21" />}>
                      Keep
                    </Show>
                  </button>
                )}
              </For>
            </div>
          </div>
          <label class={['inv-bulk-field', { 'is-staged': form().language !== 'keep' }]}>
            <span><LanguageIcon size={13} /> Lang <BulkHeld info={bulkHeld('language')} /></span>
            <select
              value={form().language}
              disabled={busy()}
              onChange={(event) => setField('language', event.currentTarget.value)}
            >
              <For each={BULK_LANGUAGES}>
                {([value, label]) => <option value={value}>{label}</option>}
              </For>
            </select>
          </label>
          <label class={['inv-bulk-field', { 'is-staged': form().foilState !== 'keep' }]}>
            <span><SparkleIcon size={13} /> Finish <BulkHeld info={bulkHeld('foilState')} /></span>
            <select
              value={form().foilState}
              disabled={busy()}
              onChange={(event) => setField('foilState', event.currentTarget.value)}
            >
              <For each={BULK_FINISHES}>
                {([value, label]) => <option value={value}>{label}</option>}
              </For>
            </select>
          </label>
          {/* Out of range the patch holds no quantity, so the field is not staged. */}
          <label class={['inv-bulk-field is-qty', { 'is-staged': bulk.patch().quantityAvailable !== undefined }]}>
            <span><QuantityIcon size={13} /> Qty <BulkHeld info={bulkHeld('quantityAvailable')} /></span>
            <input
              type="number"
              min="1"
              max={LISTING_MAX_COPIES}
              step="1"
              placeholder="Keep"
              value={form().quantity}
              disabled={busy()}
              title={`Copies for sale on each listing (1–${LISTING_MAX_COPIES})`}
              onInput={(event) => setField('quantity', event.currentTarget.value)}
            />
          </label>
          <div class={['inv-bulk-field is-loc', { 'is-staged': form().locationMode !== 'keep' }]}>
            <span class="inv-bulk-label" id="inv-bulk-loc-label"><LocationIcon size={13} /> Location <BulkHeld info={bulkHeld('location')} /></span>
            <span class="inv-bulk-inline">
              <select
                aria-labelledby="inv-bulk-loc-label"
                value={form().locationMode}
                disabled={busy()}
                onChange={(event) => setField('locationMode', event.currentTarget.value)}
              >
                <option value="keep">Keep</option>
                <option value="set">Set…</option>
                <option value="clear">Clear</option>
              </select>
              <Show when={form().locationMode === 'set'}>
                <input
                  type="text"
                  aria-label="Box or slot the listings are stored in"
                  maxLength="64"
                  list="inv-bulk-boxes"
                  placeholder="BOX-1 · 1-1"
                  value={form().location}
                  disabled={busy()}
                  onInput={(event) => setField('location', event.currentTarget.value)}
                />
              </Show>
              <datalist id="inv-bulk-boxes">
                <For each={props.boxes || []}>{(box) => <option value={box.name || box} />}</For>
              </datalist>
            </span>
          </div>
          <label class={['inv-bulk-field', { 'is-staged': form().status !== 'keep' }]}>
            <span><StatusIcon size={13} /> Status <BulkHeld info={bulkHeld('status')} /></span>
            <select
              value={form().status}
              disabled={busy()}
              onChange={(event) => setField('status', event.currentTarget.value)}
            >
              <option value="keep">Keep</option>
              <option value="active">Live</option>
              <option value="paused">Paused</option>
            </select>
          </label>
          <div class={['inv-bulk-field', { 'is-staged': moreStaged() > 0 }]}>
            <span class="inv-bulk-label"><FlagIcon size={13} /> More</span>
            <button
              type="button"
              ref={(node) => { moreAnchor = node; }}
              class={['btn ghost', { 'is-open': moreOpen() }]}
              aria-haspopup="dialog"
              aria-expanded={String(moreOpen())}
              disabled={busy()}
              title="Flags and the buyer comment"
              onClick={toggleMore}
            >
              Flags and comment
              <Show when={moreStaged() > 0}>
                <b class="inv-bulk-held">{moreStaged()}</b>
              </Show>
              <span class="inv-bulk-caret" aria-hidden="true">▾</span>
            </button>
            <Show when={moreOpen() && moreBox()}>
              {(box) => (
                <Portal mount={document.body}>
                  <div
                    ref={(node) => { moreMenu = node; }}
                    class="inv-bulk-more"
                    role="dialog"
                    aria-label={`Flags and comment for the ${count()} selected listings`}
                    style={{
                      left: `${box().left}px`,
                      top: `${box().top}px`,
                      'min-width': `${box().minWidth}px`,
                      'max-height': `${box().maxHeight}px`,
                    }}
                  >
                    <p class="pricer-menu-head">Flags and comment</p>
                    <div class="inv-bulk-more-grid">
                      <For each={BULK_FLAGS}>
                        {([key, label]) => (
                          <label class={['inv-bulk-mini', { 'is-staged': form()[key] !== 'keep' }]}>
                            <span>{label}</span>
                            <select
                              value={form()[key]}
                              disabled={busy()}
                              onChange={(event) => setField(key, event.currentTarget.value)}
                            >
                              <option value="keep">Keep</option>
                              <option value="on">Yes</option>
                              <option value="off">No</option>
                            </select>
                          </label>
                        )}
                      </For>
                    </div>
                    <div class="inv-bulk-mini">
                      <span id="inv-bulk-comment-label">Comment</span>
                      <select
                        aria-labelledby="inv-bulk-comment-label"
                        value={form().commentMode}
                        disabled={busy()}
                        onChange={(event) => setField('commentMode', event.currentTarget.value)}
                      >
                        <option value="keep">Keep</option>
                        <option value="set">Set…</option>
                        <option value="clear">Clear</option>
                      </select>
                      <Show when={form().commentMode === 'set'}>
                        <input
                          type="text"
                          aria-label="Comment shown to buyers"
                          maxLength="500"
                          placeholder="Comment for buyers"
                          value={form().sellerComment}
                          disabled={busy()}
                          onInput={(event) => setField('sellerComment', event.currentTarget.value)}
                        />
                      </Show>
                    </div>
                    <p class="pricer-hint">A field left on Keep is not changed.</p>
                  </div>
                </Portal>
              )}
            </Show>
          </div>
          <div class="inv-bulk-actions">
            <Show when={stagedCount() > 0}>
              <button type="button" class="inv-bulk-reset" disabled={busy()} onClick={() => bulk.reset()}>
                Reset
              </button>
            </Show>
            <button
              type="button"
              class="btn"
              disabled={busy() || stagedCount() === 0 || targetCount() === 0}
              title={stagedCount() === 0
                ? 'Pick at least one field to change'
                : (targetCount() === 0
                  ? 'These listings already hold every staged value'
                  : `Change ${targetCount()} ${targetCount() === 1 ? 'listing' : 'listings'}`)}
              onClick={applyBulkEdit}
            >
              {busyMode() === 'edit' ? (busyLabel() || 'Saving…') : `Apply to ${num(targetCount())}`}
            </button>
          </div>
        </div>
        <Show when={stagedCount() > 0}>
          <div class="inv-selbar-line inv-bulk-note">
            <span class="inv-bulk-only">
              <FilterIcon size={13} />
              <label class="inv-bulk-only-text">
                Only cards that are
                <select
                  value={bulk.only()}
                  disabled={busy()}
                  title="Narrow the write to cards at one condition; the selection stays as it is"
                  onChange={(event) => bulk.setOnly(event.currentTarget.value)}
                >
                  <option value="">Any</option>
                  <For each={BULK_GRADES}>
                    {([value, label]) => <option value={value} title={label}>{value}</option>}
                  </For>
                </select>
                now
              </label>
              <b class="inv-bulk-will">{num(targetCount())} of the {num(count())} selected will change</b>
            </span>
            <Show when={ctLine().text}>
              <span class="inv-bulk-ct">
                <Switch fallback={null}>
                  <Match when={ctLine().kind === 'push' || ctLine().kind === 'remove'}><BuySellIcon /></Match>
                  <Match when={ctLine().kind === 'import'}><OneWayIcon size={14} /></Match>
                </Switch>
                <span>{ctLine().text}</span>
                <Show when={ctLine().kind === 'import'}>
                  <a class="inv-bulk-ct-link" href="/profile" title="Change which way CardTrader copies your stock">
                    Change link
                  </a>
                </Show>
              </span>
            </Show>
          </div>
        </Show>
      </Show>
    </div>
  );
}

function LocLink(props) {
  const box = () => listingBox(props.loc) || props.loc;
  return (
    <a class="inv-loc" href={`/mypokoin/location/${encodeURIComponent(box())}`} title={`Everything stored in ${box()}`}>
      {props.loc}
    </a>
  );
}

/**
 * PowerTools-style listing manager for the MyPokoin desk:
 * summary tiles, a filter rail
 * and a dense thumbnail table, or stacks / titles groupings.
 */
export default function InventoryBoard(props) {
  const [query, setQuery] = createSignal('');
  const [status, setStatus] = createSignal('');
  const [conditions, setConditions] = createSignal([]);
  const chooseConditions = (next) => setConditions(normalizeConditionSelection(next));
  const [language, setLanguage] = createSignal('');
  const [origin, setOrigin] = createSignal('');
  const [duplicatesOnly, setDuplicatesOnly] = createSignal(false);
  const [sort, setSort] = createSignal('price-down');
  const [mode, setMode] = createSignal(readBoardMode());
  const morph = createViewMorph();
  function chooseMode(next) {
    morph.turn(() => setMode(next));
    writeBoardMode(next);
  }
  const [pricerSource, setPricerSource] = createSignal(
    untrack(() => props.defaultSource || (props.autoMarketColumn ? 'cardtrader' : '')),
  );
  let pricerChosen = false;
  // A cached book can paint before seller preferences arrive.
  createEffect(
    () => ({ source: props.defaultSource, auto: props.autoMarketColumn }),
    ({ source, auto }) => {
      if (pricerChosen) return;
      if (source) setPricerSource(source);
      else if (auto && !pricerSource()) setPricerSource('cardtrader');
    },
  );
  function choosePricer(next) {
    pricerChosen = true;
    setPricerSource(String(next || ''));
  }
  const userStrategies = () => props.pricing?.strategies() || [];
  const selectedStrategy = createMemo(() => {
    const val = pricerSource();
    if (!val.startsWith(STRATEGY_PREFIX)) return null;
    const id = val.slice(STRATEGY_PREFIX.length);
    return userStrategies().find((entry) => entry.id === id) || null;
  });
  const selectedMarketOption = createMemo(
    () => MARKET_PRICE_OPTIONS.find((source) => source.id === pricerSource()) || null,
  );
  const pricerOn = () => Boolean(selectedMarketOption() || selectedStrategy());
  const pricerColumnLabel = () => {
    const strat = selectedStrategy();
    if (strat) return localizeStrategyName(strat.name, props.pricing?.currencyCtx()) || strat.name;
    const opt = selectedMarketOption();
    return opt ? opt.short : 'Market';
  };
  // Pricing groups: the Group filter, the row chips and the selection bar.
  const [locationFilter, setLocationFilter] = createSignal('');
  const [gameFilter, setGameFilter] = createSignal('');
  const [gridZoom, setGridZoom] = createSignal(readGridZoom());
  const chooseGridZoom = (next) => setGridZoom(writeGridZoom(next));
  const [groupPick, setGroupPick] = createSignal('');
  const [selected, setSelected] = createSignal(new Set());
  let pickAnchor = '';
  let shiftOnCheck = false;
  function pickListing(id, { shift = false } = {}) {
    const key = String(id || '');
    if (!key) return;
    if (shift && pickAnchor) {
      const ids = view().map((row) => rowId(row)).filter(Boolean);
      const from = ids.indexOf(pickAnchor);
      const to = ids.indexOf(key);
      if (from >= 0 && to >= 0) {
        const [lo, hi] = from < to ? [from, to] : [to, from];
        const next = new Set(selected());
        for (let idx = lo; idx <= hi; idx += 1) next.add(ids[idx]);
        setSelected(next);
        pickAnchor = key;
        return;
      }
    }
    setSelected(toggleSelected(selected(), key));
    pickAnchor = key;
  }
  function onItemClick(id, event) {
    if (!props.pricing) return;
    if (!(event.ctrlKey || event.metaKey || event.shiftKey)) return;
    if (event.target?.closest?.('button, input, select, textarea')) return;
    event.preventDefault();
    event.stopPropagation();
    pickListing(id, { shift: Boolean(event.shiftKey) });
  }
  createEffect(
    () => Boolean(props.pricing),
    (enabled) => {
      if (!enabled) return undefined;
      return registerBandTarget({
        selector: '.inv-tile[data-listing-id], .inv-row[data-listing-id]',
        attr: 'data-listing-id',
        getSelected: () => selected(),
        setSelected: (next) => setSelected(next),
      });
    },
  );
  const [actionLine, setActionLine] = createSignal('');
  const [actionError, setActionError] = createSignal('');
  // The listings the "Price selected" pop-up prices (null: closed).
  const [priceIds, setPriceIds] = createSignal(null);
  const memberships = () => props.pricing?.memberships() || new Map();
  const groupName = (row) => {
    const id = memberships().get(String(row?.id ?? ''));
    return id ? props.pricing.groups().find((group) => group.id === id)?.name || '' : '';
  };

  const facets = createMemo(() => facetsOf(props.rows));
  const conditionCounts = createMemo(() => countByConditionGrade(props.rows));
  const origins = createMemo(() => originsOf(props.rows));
  const gamesInStock = createMemo(() => gamesOf(props.rows));
  // One pass over the whole book; rows look their flag up by id.
  const duplicates = createMemo(() => duplicatesOf(props.rows));
  const summary = createMemo(() => summaryOf(props.rows));
  const [prices, setPrices] = createSignal({});
  const [pricesPending, setPricesPending] = createSignal(false);
  let pricesKey = '';
  const market = (row) => {
    const strat = selectedStrategy();
    if (strat) {
      return inventoryStrategyValue(gamePrices(prices(), row, game().id), row, strat, props.pricing?.currencyCtx());
    }
    return inventoryMarketValue(gamePrices(prices(), row, game().id), row, pricerSource());
  };
  const isDiffSort = () => sort() === 'diff-up' || sort() === 'diff-down';
  const hasActiveFilters = () => Boolean(
    query().trim()
    || locationFilter()
    || gameFilter()
    || status()
    || conditions().length
    || language()
    || origin()
    || groupPick()
    || duplicatesOnly(),
  );
  function clearFilters() {
    setQuery('');
    setLocationFilter('');
    setGameFilter('');
    setStatus('');
    setConditions([]);
    setLanguage('');
    setOrigin('');
    setGroupPick('');
    setDuplicatesOnly(false);
  }
  const filteredView = createMemo(() => filterInventoryRows(props.rows, {
    query: query(),
    location: locationFilter(),
    game: gameFilter(),
    status: status(),
    conditions: conditions(),
    language: language(),
    origin: origin(),
    duplicatesOnly: duplicatesOnly() && duplicates().size > 0,
    duplicates: duplicates(),
  }).filter(groupFilter(groupPick(), memberships())));
  const view = createMemo(() => sortInventoryRows(
    filteredView(),
    sort(),
    isDiffSort()
      ? {
        marketPriceOf: (row) => {
          const val = market(row);
          return val && val.currency === 'PKN' ? val.value : null;
        },
      }
      : undefined,
  ));
  const filteredValuePkn = createMemo(() => sumInventoryValuePkn(view()));
  const viewSelectionState = createMemo(() => selectionState(selected(), view()));
  const selectedRowsList = createMemo(() => {
    const ids = selected();
    if (!ids.size) return [];
    return props.rows.filter((row) => ids.has(String(row?.id ?? '')));
  });
  // A listing the book no longer holds — deleted here, sold, or gone from the
  // server's answer — must not stay in the selection: the bar counts what it holds
  // and every action PATCHes those ids. (P1-WEB-5)
  createEffect(
    () => new Set(props.rows.map((row) => String(row?.id ?? ''))),
    (live) => {
      const ids = untrack(selected);
      const kept = [...ids].filter((id) => live.has(id));
      if (kept.length !== ids.length) setSelected(new Set(kept));
    },
  );
  const selectedValuePkn = createMemo(() => sumInventoryValuePkn(selectedRowsList()));
  // Bulk edit is staged on the selection bar itself; the table previews the new
  // condition, so the form lives here and the bar is handed one `bulk` object.
  const [bulkForm, setBulkForm] = createSignal(emptyBulkEditForm());
  const [bulkOnly, setBulkOnly] = createSignal('');
  const bulkPatch = createMemo(() => buildBulkEditPatch(bulkForm()));
  const bulkTargetIds = createMemo(() => bulkEditTargets(selectedRowsList(), bulkPatch(), bulkOnly()));
  const bulkTargetSet = createMemo(() => new Set(bulkTargetIds()));
  const bulkGrade = createMemo(() => (bulkPatch().condition ? normalizeConditionGrade(bulkPatch().condition) : ''));
  const bulkSummaries = createMemo(() => {
    const rows = selectedRowsList();
    return Object.fromEntries(BULK_HELD_KEYS.map((key) => [key, selectionFieldSummary(rows, key)]));
  });
  const ctDirection = createMemo(() => cardtraderLinkDirection({ preview: Boolean(props.preview) }));
  const bulk = {
    form: bulkForm,
    patch: bulkPatch,
    only: bulkOnly,
    setOnly: (next) => setBulkOnly(normalizeConditionGrade(next) || ''),
    setField: (key, value) => {
      // A narrowing without a staged condition would describe a write that is not there.
      if (key === 'condition' && value === 'keep') setBulkOnly('');
      setBulkForm((prev) => ({ ...prev, [key]: value }));
    },
    reset: () => {
      setBulkForm(emptyBulkEditForm());
      setBulkOnly('');
    },
    targetIds: bulkTargetIds,
    summary: (key) => bulkSummaries()[key] || { count: 0, mixed: false, value: '' },
    direction: ctDirection,
  };
  /** The grade this row would move to, or '' when it holds it already / is not written. */
  function condPreview(row, id) {
    const grade = bulkGrade();
    if (!grade || !bulkTargetSet().has(id)) return '';
    return (normalizeConditionGrade(row?.condition) || 'NM') === grade ? '' : grade;
  }
  const bulkPreviewsCond = createMemo(() => Boolean(bulkGrade() && bulkTargetIds().length));
  // One CardTrader read per signed-in page load, shared with the other screens.
  // A selection asks again: that is when the bar needs the direction, and it is
  // how a read that failed on the way in is tried once more.
  createEffect(
    () => {
      const uid = props.preview ? '' : String(authUser()?.uid || authSession()?.uid || '');
      return uid ? `${uid}:${selected().size > 0 ? 1 : 0}` : '';
    },
    (key) => {
      if (key) void ensureCardtraderStatus();
    },
  );
  // A fresh selection starts from an empty form: nothing was staged for it yet.
  createEffect(() => selected().size, (size) => {
    if (!size) {
      setBulkForm(emptyBulkEditForm());
      setBulkOnly('');
    }
  });
  // Filter the full book, but mount only one page, as the seller shop does.
  const [page, setPage] = createSignal(() => {
    query(); locationFilter(); gameFilter(); status(); conditions(); language(); origin(); groupPick(); duplicatesOnly(); sort(); mode();
    return 1;
  });
  let board;
  function choosePage(next) {
    setPage(next);
    board?.scrollIntoView({ block: 'start', behavior: 'instant' });
  }
  const pageSize = 40;
  const entries = createMemo(() => mode() === 'stacks' ? groupInventoryStacks(view())
    : mode() === 'titles' ? groupInventoryTitles(view()) : view());
  const totalPages = () => Math.max(1, Math.ceil(entries().length / pageSize));
  const safePage = () => Math.min(page(), totalPages());
  const pageEntries = createMemo(() => entries().slice((safePage() - 1) * pageSize, safePage() * pageSize));
  const visibleRows = () => mode() === 'stacks' || mode() === 'titles'
    ? pageEntries().flatMap((group) => group.postings) : pageEntries();
  const pausedCount = () => props.rows.filter(paused).length;
  const pricerZeroOnly = () => (
    selectedStrategy()
      ? strategyZeroOnly(selectedStrategy())
      : (pricerSource() === 'cardtraderzeroall'
        || pricerSource() === 'cardtraderzeropro'
        || pricerSource() === 'cardtraderzeronormal')
  );
  const initialPriceReq = untrack(() => (pricerOn() ? priceRequest(pricerZeroOnly() ? 'zero' : 'all', visibleRows()) : null));
  if (initialPriceReq && memoPrices(initialPriceReq.key)) {
    setPrices(memoPrices(initialPriceReq.key));
    pricesKey = initialPriceReq.key;
  }

  // Market comps for the current filtered rows while a pricer source or strategy is on.
  createEffect(
    () => (pricerOn()
      ? {
        source: pricerSource(),
        zeroOnly: pricerZeroOnly(),
        rows: isDiffSort() ? filteredView().slice(0, 200) : visibleRows(),
        previewComps: props.preview ? props.previewComps : null,
      }
      : null),
    (input) => {
      if (!input) {
        pricesKey = '';
        return undefined;
      }
      // Layout preview: the fixture's answers, no request.
      if (input.previewComps) {
        setPrices({ [game().id]: input.previewComps });
        return undefined;
      }
      const cacheTag = input.zeroOnly ? 'zero' : 'all';
      const { games, count, key } = priceRequest(cacheTag, input.rows);
      if (!count) return undefined;
      if (pricesKey === key) return undefined;
      const remembered = memoPrices(key);
      if (remembered) {
        pricesKey = key;
        setPrices(remembered);
        return undefined;
      }
      let cancelled = false;
      setPricesPending(true);
      (async () => {
        try {
          const token = await getBearer();
          // One game failing leaves only its own rows without a comp.
          const answers = Object.entries(await fetchPriceChecksByGame(games, token, { zeroOnly: input.zeroOnly }));
          if (!cancelled) {
            const byGame = Object.fromEntries(answers.filter(([, value]) => value));
            pricesKey = answers.every(([, value]) => value) ? key : '';
            if (pricesKey) rememberPrices(key, byGame);
            setPrices(byGame);
          }
        } catch {
          if (!cancelled) pricesKey = '';
        } finally {
          if (!cancelled) setPricesPending(false);
        }
      })();
      return () => {
        cancelled = true;
      };
    },
  );

  // Row actions: the listing the editor is open on, and the row with a write in flight.
  const [editRow, setEditRow] = createSignal(null);
  const [editDirty, setEditDirty] = createSignal(false);
  // The row whose Edit button gets the keyboard back: the drawer keeps its panel
  // across a switch, so the button that opened it is another row's by then.
  const [editReturnId, setEditReturnId] = createSignal('');
  const [busyId, setBusyId] = createSignal('');
  // A save or an unlist closes the panel itself, in the same pass that wrote the
  // row: the dirty flag it reads back is still the one from before the write, so
  // the close is told not to ask.
  let closesWithoutAsking = false;
  let search;
  const rowId = (row) => String(row?.id ?? '');
  const rowName = (row) => row?.cardName || row?.name || 'listing';

  /** The one question the drawer asks, whether it is switching rows or closing. */
  function discardQuestion(next) {
    const current = editRow();
    if (!dropsUnsavedEdits({ dirty: editDirty(), openId: rowId(current), nextId: rowId(next) })) return '';
    return `Discard your changes to ${rowName(current)}?`;
  }

  /**
   * Open the drawer on a row. Only one drawer is ever open: opening another row
   * switches it, so unsaved edits in the one already open would be lost — the
   * seller is asked first.
   */
  function openEditRow(row) {
    closesWithoutAsking = false;
    const question = discardQuestion(row);
    if (question && !window.confirm(question)) return;
    // Opening the row that is already open keeps what the seller typed.
    if (rowId(editRow()) !== rowId(row)) setEditDirty(false);
    setEditRow(row);
    setEditReturnId(rowId(row));
  }

  /** Close the drawer; edits the seller has not saved ask the same thing a switch does. */
  function closeEditRow() {
    if (!editRow()) return;
    const question = closesWithoutAsking ? '' : discardQuestion(null);
    closesWithoutAsking = false;
    if (question && !window.confirm(question)) return;
    setEditDirty(false);
    setEditRow(null);
  }

  /** A row's Edit button by listing id, whatever the board re-rendered since. */
  function rowEditButton(id) {
    return listingRowNode([...board.querySelectorAll('[data-listing-id]')], id)?.querySelector('.inv-edit') || null;
  }

  /** Keyboard focus back onto a row's Edit button, else the search box. */
  function focusRowEdit(id) {
    (rowEditButton(id) || search)?.focus();
  }

  /** The board row follows a saved listing; the editor stays where it is. */
  function applySavedRow(saved) {
    props.onRowSaved?.(saved);
    setActionError('');
    setActionLine('Listing updated.');
  }

  function saveRow(saved, note = '') {
    // The save took what was unsaved, so the close that follows is not a discard.
    closesWithoutAsking = true;
    applySavedRow(saved);
    // The new price can take the listing out of its pricing group, as on the desk.
    const left = leftGroupLine(saved);
    // The drawer closes on a save, so a CardTrader side that did not go through
    // belongs in this line: the panel's own message would leave with it.
    setActionLine(['Listing updated.', left, note].filter(Boolean).join(' '));
    // The dialog closes after this and its focus restore finds a detached
    // button, because the changed row re-rendered: hand the keyboard back to it.
    queueMicrotask(() => focusRowEdit(rowId(saved)));
  }

  /** One confirm, then the soft unlist. True only when the listing went away. */
  async function removeRow(row) {
    const id = rowId(row);
    if (!id) return false;
    const name = rowName(row);
    const extra = cardtraderLinked(row) ? ' It is also taken off CardTrader.' : '';
    if (!window.confirm(`Remove ${name} from your shop?${extra}`)) return false;
    const list = visibleRows();
    const at = list.findIndex((entry) => rowId(entry) === id);
    const neighbour = list[at + 1] || list[at - 1];
    if (props.preview) {
      props.onRowRemoved?.(id);
      setActionLine(`${name} is no longer listed.`);
      queueMicrotask(() => focusRowEdit(rowId(neighbour)));
      return true;
    }
    setBusyId(id);
    setActionError('');
    try {
      const token = await getBearer();
      if (!token) {
        setActionError('Sign in again to remove a listing.');
        return false;
      }
      await cancelListing(id, token, authUser()?.uid || authSession()?.uid || '');
      props.onRowRemoved?.(id);
      setActionLine(`${name} is no longer listed.`);
      queueMicrotask(() => focusRowEdit(rowId(neighbour)));
      return true;
    } catch (err) {
      setActionError(err?.status === 401 ? 'Sign in again to remove a listing.' : (err?.message || 'Could not remove the listing.'));
      return false;
    } finally {
      setBusyId('');
    }
  }

  /** The panel's Delete: a listing that went away has no edits left to discard either. */
  async function removeRowFromDrawer(row) {
    const removed = await removeRow(row);
    if (removed) closesWithoutAsking = true;
    return removed;
  }

  /** Run one bulk edit or bulk unlist patch across selected listing ids (chunked canonically). */
  async function runBulkPatch(ids, patch, onProgress) {
    const list = (ids || []).map((id) => String(id || '').trim()).filter(Boolean);
    if (!list.length) return { line: '', failedIds: [], errorLine: '' };
    const isUnlist = patch?.status === 'inactive';
    if (props.preview) {
      if (isUnlist) {
        props.onBulkApplied?.([], list);
        return { line: bulkEditSummaryLine({ removed: list.length }), failedIds: [], errorLine: '' };
      }
      const patched = list.map((id) => ({ id, ...patch }));
      props.onBulkApplied?.(patched, []);
      return { line: bulkEditSummaryLine({ updated: list.length }), failedIds: [], errorLine: '' };
    }
    const token = await getBearer();
    if (!token) {
      throw new Error(isUnlist ? 'Sign in again to remove listings.' : 'Sign in again to edit listings.');
    }
    const updated = [];
    const removed = [];
    const failed = [];
    const chunkSize = bulkPatchChunkSize(patch);
    for (let i = 0; i < list.length; i += chunkSize) {
      onProgress?.(i, list.length);
      const slice = list.slice(i, i + chunkSize);
      const res = await bulkUpdateListings(slice, patch, token);
      if (Array.isArray(res?.updated)) updated.push(...res.updated);
      if (Array.isArray(res?.removed)) removed.push(...res.removed);
      if (Array.isArray(res?.failed)) failed.push(...res.failed);
      onProgress?.(Math.min(i + slice.length, list.length), list.length);
    }
    if (updated.length || removed.length) {
      props.onBulkApplied?.(updated, removed);
    }
    const failedIds = failed.map((entry) => String(entry?.id || '').trim()).filter(Boolean);
    return {
      line: bulkEditSummaryLine({
        updated: updated.length,
        removed: removed.length,
      }),
      failedIds,
      errorLine: bulkFailureLine(failed),
    };
  }

  return (
    <section class={['inv-board', { 'has-edit-drawer': editRow() }]} aria-label="My listings" ref={(node) => { board = node; morph.ref(node); }}>
      <Show when={props.showHeader !== false}>
        <div class="mypokoin-panel-head">
          <h2>Live listings</h2>
        </div>
      </Show>
      <Show when={props.showSummary !== false}>
        <div class="inv-summary">
          <StatTile value={summary().listings.toLocaleString('en-US')} label="Live listings" />
          <StatTile value={summary().cards.toLocaleString('en-US')} label="Cards in stock" />
          <StatTile value={props.formatPrice(summary().listedPkn)} label="Total asking" tone="gold" />
          <StatTile value={pausedCount().toLocaleString('en-US')} label="Paused" />
        </div>
      </Show>

      <div class="inv-toolbar">
        <div class="inv-toolbar-row is-primary">
          <input
            class="inv-search"
            type="search"
            placeholder="Search name, set, #, box…"
            value={query()}
            onInput={(event) => setQuery(event.target.value)}
            aria-label="Search listings"
            ref={(node) => { search = node; }}
          />
          <select
            class={['inv-select', 'inv-pricer-select', { 'is-active': pricerOn() }]}
            prop:value={pricerSource()}
            onChange={(event) => choosePricer(event.target.value)}
            aria-label="Compare market price or strategy"
            title="Compare listings against normal market prices or one of your strategies"
          >
            <option value="">Compare: Off</option>
            <optgroup label="Market prices">
              <For each={MARKET_PRICE_OPTIONS}>
                {(source) => (
                  <option value={source.id} selected={source.id === pricerSource()}>
                    {source.label}
                  </option>
                )}
              </For>
            </optgroup>
            <Show when={userStrategies().length}>
              <optgroup label="My strategies">
                <For each={userStrategies()} keyed={(entry) => entry.id}>
                  {(entry) => {
                    const val = () => `${STRATEGY_PREFIX}${entry().id}`;
                    const label = () => localizeStrategyName(entry().name, props.pricing?.currencyCtx()) || entry().name;
                    return (
                      <option value={val()} selected={val() === pricerSource()}>
                        {label()}
                      </option>
                    );
                  }}
                </For>
              </optgroup>
            </Show>
          </select>
          <select
            class="inv-select inv-sort"
            prop:value={sort()}
            onChange={(event) => setSort(event.target.value)}
            aria-label="Sort"
          >
            <For each={INVENTORY_SORTS}>
              {(key) => (
                <option value={key} selected={key === sort()}>
                  {SORT_LABELS[key] || key}
                </option>
              )}
            </For>
          </select>
          <div class="inv-layout" role="group" aria-label="Listing view">
            <For each={BOARD_MODES}>
              {([id, label]) => (
                <button type="button" class={{ on: mode() === id }} aria-pressed={mode() === id} onClick={() => chooseMode(id)}>
                  {label}
                </button>
              )}
            </For>
          </div>
          <Show when={mode() === 'grid'}>
            <GridZoomControl value={gridZoom()} onChange={chooseGridZoom} />
          </Show>
        </div>

        <div class="inv-toolbar-row is-filters">
          <div class="inv-status-seg" role="group" aria-label="Status filter">
            <For each={STATUS_CHIPS}>
              {(chip) => (
                <button
                  type="button"
                  class={['inv-seg-btn', `is-status-${chip.id || 'all'}`, { on: status() === chip.id }]}
                  aria-pressed={status() === chip.id}
                  onClick={() => setStatus(chip.id)}
                >
                  {chip.label}
                </button>
              )}
            </For>
          </div>
          <ConditionFilter
            compact
            value={conditions()}
            onChange={chooseConditions}
            counts={conditionCounts()}
            ariaLabel="Filter listings by condition"
          />
          <LocationFilter
            value={locationFilter()}
            onChange={setLocationFilter}
            boxes={facets().boxes}
            unlocatedCount={facets().unlocatedCount}
          />
          <Show when={gamesInStock().length > 1 || gameFilter()}>
            <select class="inv-select" value={gameFilter()} onChange={(event) => setGameFilter(event.target.value)} aria-label="Game">
              <option value="">All games</option>
              <For each={gamesInStock()} keyed={(entry) => entry.id}>
                {(entry) => <option value={entry().id}>{`${GAMES[entry().id]?.name || entry().id} (${entry().count})`}</option>}
              </For>
            </select>
          </Show>
          <Show when={facets().languages.length > 1}>
            <select class="inv-select" value={language()} onChange={(event) => setLanguage(event.target.value)} aria-label="Language">
              <option value="">All languages</option>
              <For each={facets().languages}>{(key) => <option value={key}>{key}</option>}</For>
            </select>
          </Show>
          <Show when={origins().length > 1}>
            <select class="inv-select" value={origin()} onChange={(event) => setOrigin(event.target.value)} aria-label="Source">
              <option value="">All channels</option>
              <For each={origins()} keyed={(entry) => entry.id}>{(entry) => <option value={entry().id}>{`${entry().label} (${entry().count})`}</option>}</For>
            </select>
          </Show>
          <Show when={props.pricing?.groups().length}>
            <select class="inv-select" value={groupPick()} onChange={(event) => setGroupPick(event.target.value)} aria-label="Group">
              <option value="">All groups</option>
              <option value={NO_GROUP}>No group</option>
              <For each={props.pricing.groups()} keyed={(group) => group.id}>{(group) => <option value={group().id}>{group().name}</option>}</For>
            </select>
          </Show>
          <Show when={duplicates().size > 0}>
            <button
              type="button"
              class={['inv-chip', 'inv-dup-chip', { on: duplicatesOnly() }]}
              aria-pressed={duplicatesOnly()}
              title="Same card, condition, language and finish from more than one channel, not stored in separate slots"
              onClick={() => setDuplicatesOnly(!duplicatesOnly())}
            >
              Duplicates · {duplicates().size}
            </button>
          </Show>
          <div class="inv-toolbar-meta">
            <Show when={hasActiveFilters()}>
              <button type="button" class="inv-reset-btn" onClick={clearFilters}>Reset</button>
            </Show>
            <span class="inv-count-meta" aria-live="polite">
              {hasActiveFilters()
                ? `${view().length.toLocaleString('en-US')} / ${props.rows.length.toLocaleString('en-US')}`
                : `${view().length.toLocaleString('en-US')} ${view().length === 1 ? 'listing' : 'listings'}`}
              <Show when={hasActiveFilters() && filteredValuePkn() > 0}>
                {' · '}
                {props.formatPrice(filteredValuePkn())}
              </Show>
            </span>
            <Show when={props.pricing && view().length > 0 && selected().size === 0}>
              <button
                type="button"
                class="inv-select-all-btn"
                onClick={() => setSelected(selectRows(selected(), view(), true))}
              >
                Select all
              </button>
            </Show>
          </div>
        </div>
      </div>

      <Show when={props.pricing && selected().size > 0}>
        <SelectionBar
          pricing={props.pricing}
          bulk={bulk}
          selected={selected()}
          selectedRows={selectedRowsList()}
          boxes={facets().boxes}
          filtered={view()}
          selectedPkn={selectedValuePkn()}
          filteredPkn={filteredValuePkn()}
          formatPrice={props.formatPrice}
          pricerHref={props.preview ? '/mypokoin/pricer?mypokoinPreview&view=strategies' : '/mypokoin/pricer?view=strategies'}
          onSelectAll={() => setSelected(selectRows(selected(), view(), true))}
          onClear={() => setSelected(new Set())}
          onBulkEdit={(ids, patch, onProgress) => runBulkPatch(ids, patch, onProgress)}
          onBulkDelete={(ids, onProgress) => runBulkPatch(ids, { status: 'inactive' }, onProgress)}
          onError={setActionError}
          onDone={(line, keepIds = []) => {
            setSelected(new Set(keepIds));
            setActionLine(line);
          }}
          onPrice={(props.preview || accountSilver()) ? () => {
            setActionLine('');
            setPriceIds([...selected()]);
          } : undefined}
        />
      </Show>
      <Show when={props.pricing && (props.preview || accountSilver()) ? priceIds() : null}>
        {(ids) => (
          <PricerPopup
            mode="board"
            count={ids().length}
            listingIds={ids()}
            pricing={props.pricing}
            strategies={props.pricing.strategies()}
            groups={props.pricing.groups()}
            onApplied={() => {
              setSelected(new Set());
              props.onApplied?.();
            }}
            onClose={() => setPriceIds(null)}
          />
        )}
      </Show>
      <Alert>{actionError()}</Alert>
      <Show when={actionLine()}><p class="ct-connect-ok pricer-result-line" role="status">{actionLine()}</p></Show>
      <Show when={editRow()}>
        {(row) => (
          <ListingEditDrawer
            row={row()}
            game={rowMarketplaceGame(row())}
            preview={props.preview}
            previewComps={props.previewComps}
            pricing={props.pricing}
            onDirty={setEditDirty}
            onClose={closeEditRow}
            restoreFocus={() => rowEditButton(editReturnId())}
            onSaved={saveRow}
            onRowUpdated={applySavedRow}
            onDelete={() => removeRowFromDrawer(row())}
          />
        )}
      </Show>

      <Switch>
        <Match when={mode() === 'stacks'}>
          <div class="loc-list">
            <For each={pageEntries()}>
              {(stack) => (
                <div class="loc-stack">
                  <div class="loc-stack-head" data-morph-card="true">
                    <a class="inv-card" href={inventoryListingHref(stack)}>
                      <RowThumb row={stack} morphKey={rowId(stack.postings?.[0])} />
                      <span class="inv-card-txt" data-morph-text="true">
                        <strong>{stack.cardName}</strong>
                        <span class="inv-card-sub">
                          {stack.setName}{stack.collectorNumber ? `${stack.setName ? ' · ' : ''}#${stack.collectorNumber}` : ''}
                        </span>
                      </span>
                    </a>
                    <span class="loc-stack-meta">
                      <CondChip condition={stack.condition} />
                      <span class="loc-count">
                        <strong>{stack.postingCount}</strong>
                        {' '}
                        {stack.postingCount === 1 ? 'posting' : 'postings'}
                        {' · '}
                        {stack.copies} {stack.copies === 1 ? 'copy' : 'copies'}
                      </span>
                    </span>
                  </div>
                  <div class="loc-postings">
                    <For each={stack.postings}>
                      {(row) => (
                        <div class="loc-posting-line" data-listing-id={rowId(row)} data-morph-card="true">
                          <a class="loc-posting" href={inventoryListingHref(row)}>
                            <span class="loc-posting-date">{inventoryRowDate(row) || '—'}</span>
                            <span class="inv-qty num">{qty(row)}×</span>
                            <span class="inv-price num">{props.formatPrice(row?.pricePkn ?? row?.price_pkn)}</span>
                            <Show when={pricerOn()}><MarketCell value={market(row)} pending={pricesPending()} currency={props.priceCurrency} /></Show>
                            <span class={['inv-status', paused(row) ? 'is-paused' : 'is-live']}>{paused(row) ? 'Paused' : 'Live'}</span>
                            <OriginTags row={row} duplicates={duplicates()} />
                          </a>
                          <RowActions row={row} busy={busyId() === rowId(row)} onEdit={openEditRow} onDelete={removeRow} />
                        </div>
                      )}
                    </For>
                  </div>
                </div>
              )}
            </For>
          </div>
        </Match>
        <Match when={mode() === 'titles'}>
          <div class="loc-list">
            <For each={pageEntries()}>
              {(group) => (
                <div class="loc-stack">
                  <div class="loc-stack-head" data-morph-card="true">
                    <span class="inv-card">
                      <RowThumb row={group.postings[0]} morphKey={rowId(group.postings?.[0])} />
                      <span class="inv-card-txt" data-morph-text="true">
                        <strong>{group.title}</strong>
                        <span class="inv-card-sub">
                          {group.printings} {group.printings === 1 ? 'printing' : 'printings'}
                          {' · '}
                          {group.postingCount} {group.postingCount === 1 ? 'posting' : 'postings'}
                          {' · '}
                          {group.copies} {group.copies === 1 ? 'copy' : 'copies'}
                          {' · '}
                          asking {props.formatPrice(group.askingPkn)}
                        </span>
                      </span>
                    </span>
                  </div>
                  <div class="loc-postings">
                    <For each={group.postings}>
                      {(row) => {
                        const setName = String(row?.setName || row?.set_name || '').trim();
                        const collector = String(row?.collectorNumber || row?.collector_number || '').trim();
                        const flag = listingLanguageFlag(row?.language);
                        return (
                          <div class="loc-posting-line" data-listing-id={rowId(row)} data-morph-card="true">
                            <a class="loc-posting" href={inventoryListingHref(row)}>
                              <RowThumb row={row} morphKey={rowId(row)} />
                              <span class="inv-card-txt" data-morph-text="true">
                                <strong>{setName || group.title}</strong>
                                <span class="inv-card-sub">
                                  {collector ? `#${collector}` : ''}
                                  {flag ? `${collector ? ' · ' : ''}${flag.code.toUpperCase()}` : ''}
                                </span>
                                <OriginTags row={row} duplicates={duplicates()} />
                              </span>
                              <CondChip condition={row?.condition} />
                              <span class="inv-qty num">{qty(row)}×</span>
                              <span class="inv-price num">{props.formatPrice(row?.pricePkn ?? row?.price_pkn)}</span>
                              <Show when={pricerOn()}><MarketCell value={market(row)} pending={pricesPending()} currency={props.priceCurrency} /></Show>
                              <span class={['inv-status', paused(row) ? 'is-paused' : 'is-live']}>{paused(row) ? 'Paused' : 'Live'}</span>
                            </a>
                            <RowActions row={row} busy={busyId() === rowId(row)} onEdit={openEditRow} onDelete={removeRow} />
                          </div>
                        );
                      }}
                    </For>
                  </div>
                </div>
              )}
            </For>
          </div>
        </Match>
        <Match when={mode() === 'grid'}>
          <Show when={view().length} fallback={<p class="inv-empty">No listings match the current filters.</p>}>
            <div class="collection-tile-grid inv-grid" style={gridZoomStyle(gridZoom())}>
              <For each={pageEntries()}>
                {(row) => {
                  const id = rowId(row);
                  return (
                    <div
                      class={['inv-tile', { 'is-picked': selected().has(id) }]}
                      data-listing-id={id}
                      data-morph-card="true"
                      onClick={(event) => onItemClick(id, event)}
                    >
                      <ListingTile
                        row={row}
                        showGameBadge={gamesInStock().length > 1}
                        formatPrice={props.formatPrice}
                        duplicates={duplicates()}
                        showPick={Boolean(props.pricing)}
                        picked={selected().has(id)}
                        onPickPointerDown={(event) => { shiftOnCheck = Boolean(event.shiftKey); }}
                        onTogglePick={() => {
                          const shift = shiftOnCheck;
                          shiftOnCheck = false;
                          pickListing(id, { shift });
                        }}
                        showSilver={accountSilver()}
                        onOpenMarket={(source) => void openCardMarketSource(row, source, row?.marketplaceGame || row?.marketplace_game || game().id)}
                        busy={busyId() === id}
                        onEdit={openEditRow}
                        onDelete={removeRow}
                      />
                    </div>
                  );
                }}
              </For>
            </div>
          </Show>
        </Match>
        <Match when={true}>
          <div class={['inv-table', { 'has-mkt': pricerOn(), 'has-pick': Boolean(props.pricing), 'is-bulk-preview': bulkPreviewsCond() }]}>
            <div class="inv-head">
              <Show when={props.pricing}>
                <label
                  class="inv-pick"
                  title={
                    viewSelectionState() === 'all'
                      ? `Deselect all ${view().length.toLocaleString('en-US')} matching ${view().length === 1 ? 'listing' : 'listings'}`
                      : `Select all ${view().length.toLocaleString('en-US')} matching ${view().length === 1 ? 'listing' : 'listings'}`
                  }
                >
                  <input
                    type="checkbox"
                    aria-label={
                      viewSelectionState() === 'all'
                        ? `Deselect all ${view().length} matching ${view().length === 1 ? 'listing' : 'listings'}`
                        : `Select all ${view().length} matching ${view().length === 1 ? 'listing' : 'listings'}`
                    }
                    disabled={view().length === 0}
                    checked={viewSelectionState() === 'all'}
                    prop:indeterminate={viewSelectionState() === 'some'}
                    onChange={(event) => setSelected(selectRows(selected(), view(), event.target.checked))}
                  />
                </label>
              </Show>
              <span>Card</span>
              <span>Cond</span>
              <span>Lang</span>
              <span class="num">Qty</span>
              <span class="num">Price</span>
              <Show when={pricerOn()}>
                <span class="num inv-mkt-head" title={pricerColumnLabel()}>
                  {pricerColumnLabel()}
                </span>
              </Show>
              <span>Status</span>
              <span>Listed</span>
              <span />
              <span class="inv-act-head">Actions</span>
            </div>
            <For each={pageEntries()}>
              {(row) => {
                const setName = String(row?.setName || row?.set_name || '').trim();
                const collector = String(row?.collectorNumber || row?.collector_number || '').trim();
                const loc = String(row?.location || '').trim();
                const flag = listingLanguageFlag(row?.language);
                const id = String(row?.id ?? '');
                const cells = (
                  <>
                    <span class="inv-card">
                      <RowThumb row={row} morphKey={rowId(row)} />
                      <span class="inv-card-txt" data-morph-text="true">
                        <strong>{row?.cardName || row?.name || 'Listing'}</strong>
                        <span class="inv-card-sub">
                          {setName}{collector ? `${setName ? ' · ' : ''}#${collector}` : ''}
                          <Show when={loc}><LocLink loc={loc} /></Show>
                        </span>
                        <span class="inv-row-tags">
                          <Show when={gamesInStock().length > 1 || rowMarketplaceGame(row) !== 'pokemon'}>
                            <span class="inv-game-chip">{GAMES[rowMarketplaceGame(row)]?.name || rowMarketplaceGame(row)}</span>
                          </Show>
                          <OriginTags row={row} duplicates={duplicates()} />
                          <Show when={groupName(row)}>
                            {(name) => <span class="inv-group-chip" title={`Pricing group ${name()}`}>{name()}</span>}
                          </Show>
                        </span>
                      </span>
                    </span>
                    <span class="inv-cond">
                      <Show
                        when={condPreview(row, id)}
                        fallback={<CondChip condition={row?.condition} titled width="40" height="28" />}
                      >
                        {(grade) => (
                          <span
                            class="inv-cond-preview"
                            role="img"
                            aria-label={`Condition changes from ${normalizeConditionGrade(row?.condition) || 'NM'} to ${grade()}`}
                            title={`The staged bulk edit sets this listing to ${grade()}`}
                          >
                            <span class="inv-cond-was" aria-hidden="true">
                              <CondChip condition={row?.condition} width="30" height="21" />
                            </span>
                            <ArrowRightIcon class="inv-cond-arrow" size={13} />
                            <CondChip condition={grade()} width="34" height="24" />
                          </span>
                        )}
                      </Show>
                    </span>
                    <span class="inv-lang">
                      <Show when={flag} fallback={<span class="inv-flag is-empty" />}>
                        <img class="inv-flag" src={flag.src} alt={flag.code} title={flag.code.toUpperCase()} width="18" height="18" loading="lazy" />
                      </Show>
                      <span class="inv-lang-code">{flag ? flag.code.toUpperCase() : '—'}</span>
                    </span>
                    <span class="inv-qty num">{qty(row)}</span>
                    <span class="inv-price num">{props.formatPrice(row?.pricePkn ?? row?.price_pkn)}</span>
                    <Show when={pricerOn()}><MarketCell value={market(row)} pending={pricesPending()} currency={props.priceCurrency} /></Show>
                    <span><RowStatus status={row?.status} /></span>
                    <span class="inv-date">{inventoryRowDate(row) || '—'}</span>
                    <span class="inv-chev" aria-hidden="true">›</span>
                  </>
                );
                return (
                  <div
                    class={['inv-row', { 'has-pick': Boolean(props.pricing), 'is-picked': selected().has(id) }]}
                    data-listing-id={id}
                    data-morph-card="true"
                    onClick={(event) => onItemClick(id, event)}
                  >
                    <Show when={props.pricing}>
                      <label
                        class="inv-pick"
                        onPointerDown={(event) => { shiftOnCheck = Boolean(event.shiftKey); }}
                        onClick={(event) => event.stopPropagation()}
                      >
                        <input
                          type="checkbox"
                          aria-label={`Select ${row?.cardName || row?.name || 'listing'}`}
                          checked={selected().has(id)}
                          onChange={() => {
                            const shift = shiftOnCheck;
                            shiftOnCheck = false;
                            pickListing(id, { shift });
                          }}
                        />
                      </label>
                    </Show>
                    <a class="inv-row-link" href={inventoryListingHref(row)}>{cells}</a>
                    <RowActions row={row} busy={busyId() === id} onEdit={openEditRow} onDelete={removeRow} />
                  </div>
                );
              }}
            </For>
            <Show when={!view().length}>
              <p class="inv-empty">No listings match the current filters.</p>
            </Show>
          </div>
        </Match>
      </Switch>
      <Show when={entries().length > pageSize}>
        <nav class="seller-pager" aria-label="Inventory pages">
          <button type="button" class="btn ghost" disabled={safePage() <= 1}
            onClick={() => choosePage(safePage() - 1)}>Previous</button>
          <span class="seller-pager-status" aria-live="polite">
            Page {safePage()} / {totalPages()} · {view().length} listings
          </span>
          <button type="button" class="btn ghost" disabled={safePage() >= totalPages()}
            onClick={() => choosePage(safePage() + 1)}>Next</button>
        </nav>
      </Show>
    </section>
  );
}
