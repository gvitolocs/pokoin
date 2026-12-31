import { createEffect, createMemo, createSignal, flush, For, lazy, Loading, onSettled, Show, untrack } from 'solid-js';
import { gridZoomStyle } from '@market/grid-zoom.js';
import { saveCardTraderZeroPick } from '@market/api.js';
import {
  confirmPickEntry,
  dirtyPickEntries,
  dropPickEntry,
  dropUnsentPicks,
  effectivePick,
  groupLinesByGame,
  inventoryNote,
  lineChoices,
  lineCopies,
  lineDone,
  lineKeyOf,
  lineMatches,
  lineQuantity,
  pickActionBody,
  pickedFromText,
  pickingOrdersMatch,
  pickChoices,
  pickTaken,
  pickSaveBody,
  readPickCache,
  reconcilePickCache,
  retryableSaveError,
  setPickEntry,
  takeLegacyPicked,
  UNAVAILABLE_ISSUE,
  undoListingIds,
  writePickCache,
  zeroPickCsv,
} from '@market/zero-pick.js';
import { boxGroups, boxTitle, pickableLines, QUICK_SORTS, quickSort, undoPlan } from '@market/zero-boxes.js';
import { formatOrderMoney } from '@market/order-status.js';
import { DEFAULT_SORT_FIELDS, sortZeroLines } from '@market/zero-sort.js';
import '@market/zero-pack.css';
import { createPointerDrag } from '../lib/pointer-drag.js';
import { getBearer } from '../stores/auth.js';
import { DeskPanel } from './Desk.jsx';
import '@market/zero-boxes.css';
import BoxView from './zero/BoxView.jsx';
import PackHead from './zero/PackHead.jsx';
import { InfoIcon, PrintIcon, UndoIcon } from './zero/zero-icons.jsx';
import ZeroList from './zero/ZeroList.jsx';
import ZeroTile from './zero/ZeroTile.jsx';

// Loaded on first use: most visits never open a dialog or picking mode.
const PickingMode = lazy(() => import('./zero/PickingMode.jsx'));
const IssueDialog = lazy(() => import('./zero/ZeroDialogs.jsx').then((m) => ({ default: m.IssueDialog })));
const PackInfoDialog = lazy(() => import('./zero/ZeroDialogs.jsx').then((m) => ({ default: m.PackInfoDialog })));
const SwapDialog = lazy(() => import('./zero/ZeroDialogs.jsx').then((m) => ({ default: m.SwapDialog })));

function day(value) {
  const parsed = value ? new Date(value) : null;
  return parsed && !Number.isNaN(parsed.getTime())
    ? parsed.toLocaleDateString(undefined, { weekday: 'short', day: 'numeric', month: 'short' })
    : '—';
}

function storage() {
  try {
    return window.localStorage;
  } catch (_) {
    return null;
  }
}

const NO_STORAGE = { getItem: () => null, setItem() {}, removeItem() {} };

/** Power Tools-style CSV of one shipment; unsaved issues overlay from the local cache. */
export function downloadCsv(order, cache) {
  const overlay = cache || readPickCache(storage() || NO_STORAGE, String(order.orderId));
  const blob = new Blob([zeroPickCsv(order, overlay)], { type: 'text/csv;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const link = document.createElement('a');
  link.href = url;
  link.download = `zero-${String(order.code || order.orderId).replace(/[^\w.-]+/g, '_')}.csv`;
  document.body.append(link);
  link.click();
  link.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/** A read-only tile (the "waiting for the next merge" list). */
export function ZeroLine(props) {
  return <ZeroTile item={props.item} horizontal={props.horizontal} />;
}

const PICK_ERRORS = {
  not_identical: 'That copy is not identical to the sold one.',
  insufficient_quantity: 'That box has fewer copies than this line.',
  allocated_copy_gone: 'The sold copy is no longer in your inventory, so this pick cannot be undone.',
  copy_already_picked: "That box's copy was already picked for another line; choose another box",
  line_already_picked: 'This line was already picked from another box; undo it first',
  pick_changed: 'That pick changed meanwhile; reload and try again.',
};

/** Pick refusals that mean the list this pack renders is older than the server's. */
const PICK_STALE_CODES = new Set(['copy_already_picked', 'insufficient_quantity', 'line_already_picked']);

function pickErrorMessage(err) {
  return PICK_ERRORS[err?.body?.code] || err?.message || 'the server refused this change.';
}

/**
 * The refusal of a copy the list already marked taken. It says "choose another
 * box" only while another box is offered: with nothing eligible left the choice
 * does not exist, so the picker reads why and reports the line instead.
 */
function pickRefusalMessage(line) {
  const chooser = pickChoices(line, { enabled: true });
  if (chooser.offers.length) return PICK_ERRORS.copy_already_picked;
  return chooser.notice || PICK_ERRORS.copy_already_picked;
}

function DropRow(props) {
  return (
    <div
      class={['zero-column', { 'is-over': props.over }]}
      data-drop-zone={props.zone}
      ref={(element) => props.setZone?.(props.zone, element)}
    >
      <DeskPanel flush title={props.title} extra={<span class="zero-progress">{props.hint}</span>}>
        <Show
          when={props.groups.length}
          fallback={<p class="zero-drop-empty">{props.picked ? 'Nothing picked yet. Drag a card down, or click Pick.' : 'Nothing left to pick.'}</p>}
        >
          <div class={['zero-grid', { 'is-horizontal': props.horizontal, 'has-zoom': Boolean(props.zoom) }]} style={props.zoom ? gridZoomStyle(props.zoom) : undefined}>
            <For each={props.groups}>
              {(group) => (
                <>
                  <h3 class="zero-game-head">
                    {group.label}
                    <span>{group.cards} card{group.cards === 1 ? '' : 's'}</span>
                  </h3>
                  <For each={group.lines}>
                    {(entry) => (
                      <ZeroTile
                        item={entry.line}
                        horizontal={props.horizontal}
                        place={props.places.get(lineKeyOf(entry.line))}
                        pick={props.pickOf(entry.line)}
                        done={props.isDone(entry.line)}
                        busy={props.isBusy(entry.line)}
                        match={props.matches.has(lineKeyOf(entry.line))}
                        current={props.current === lineKeyOf(entry.line)}
                        note={props.notes?.[lineKeyOf(entry.line)]}
                        error={props.errors?.[lineKeyOf(entry.line)]}
                        pickedFrom={props.pickedFromOf?.(entry.line)}
                        onPick={props.onPick}
                        onUndo={props.onUndo}
                        onSwap={props.onSwap}
                        onIssue={props.onIssue}
                        onUnavailable={props.onUnavailable}
                        onClearIssue={props.onClearIssue}
                        onPointerDown={(event, payload) => props.onPointerDown?.(event, payload, props.zone)}
                        onPointerMove={props.onPointerMove}
                        onPointerUp={props.onPointerUp}
                        onPointerCancel={props.onPointerCancel}
                      />
                    )}
                  </For>
                </>
              )}
            </For>
          </div>
        </Show>
      </DeskPanel>
    </div>
  );
}

/**
 * Lines under game headers while the sort starts with Game (one header per
 * game is then contiguous); any other sort is one "Picking order" group so
 * headers never reorder the lines. "Sort by PT order" is one PT group.
 */
export function groupsFor(lines, mode) {
  if (mode === 'game') return groupLinesByGame(lines);
  return lines.length ? [{
    game: mode,
    label: mode === 'pt' ? 'Power Tools order' : 'Picking order',
    lines: lines.map((line, index) => ({ line, place: index + 1 })),
    cards: lines.reduce((sum, line) => sum + lineQuantity(line), 0),
  }] : [];
}

/** Tiles of the read-only "waiting for the next merge" list, in the chosen sort and view. */
export function PendingList(props) {
  const lines = createMemo(() => sortZeroLines(props.items || [], props.sortFields || DEFAULT_SORT_FIELDS));
  const groups = () => groupsFor(lines(), String(props.sortFields?.[0] || '').startsWith('game.') ? 'game' : 'sorted');
  const places = createMemo(() => new Map(lines().map((line, index) => [lineKeyOf(line), index + 1])));
  const readPick = (line) => ({ picked: Number(line?.picked) || 0, issue: line?.issue || null });
  return (
    <Show
      when={props.view === 'list'}
      fallback={(
        <div class={['zero-grid', { 'is-horizontal': props.view === 'images-horizontal', 'has-zoom': Boolean(props.zoom) }]} style={props.zoom ? gridZoomStyle(props.zoom) : undefined}>
          <For each={lines()}>{(item) => <ZeroLine item={item} horizontal={props.view === 'images-horizontal'} />}</For>
        </div>
      )}
    >
      <ZeroList groups={groups()} places={places()} pickOf={readPick} isDone={() => false} readOnly />
    </Show>
  );
}

/**
 * One weekly Zero shipment in the seller's sort. A pick moves inventory
 * (POST /api/cardtrader-zero-pick with action pick / undo): it is sent once,
 * with the button disabled until the answer, and never replayed from the
 * offline cache. Issues keep the cache: unsaved ones retry on load / online.
 */
export function ShipmentPanel(props) {
  const order = () => props.order;
  const orderId = () => String(order().orderId);
  const store = () => storage() || NO_STORAGE;

  let current = untrack(() => {
    const items = order().items;
    const cache = dropUnsentPicks(reconcilePickCache(readPickCache(store(), orderId()), items), items);
    takeLegacyPicked(store(), orderId()); // old per-browser ticks never move inventory: dropped
    writePickCache(store(), orderId(), cache);
    return cache;
  });
  const [cache, setCache] = createSignal(current);
  const [errors, setErrors] = createSignal({});
  const [notes, setNotes] = createSignal({});
  const [busyKeys, setBusyKeys] = createSignal([]);
  // The box each line was just picked from (before a reload brings the stored pick back).
  const [boxes, setBoxes] = createSignal({});
  const [batch, setBatch] = createSignal(null);
  const [undoStack, setUndoStack] = createSignal([]);
  const [lastText, setLastText] = createSignal('');
  const canUndo = () => undoStack().length > 0;
  let batchRunning = false;
  let undoRunning = false;
  const inFlight = new Set();
  const pickFlight = new Set();
  const setKeyed = (setter) => (lineKey, message) => setter((all) => {
    const next = { ...all };
    if (message) next[lineKey] = message;
    else delete next[lineKey];
    return next;
  });
  const setError = setKeyed(setErrors);
  const setNote = setKeyed(setNotes);

  function commit(next) {
    current = next;
    setCache(next);
    writePickCache(store(), untrack(orderId), next);
  }

  // Fresh server data: server wins for every saved line.
  createEffect(
    () => order().items,
    (items) => {
      commit(reconcilePickCache(current, items));
    },
    { defer: true },
  );

  /** Saves an issue change (the only cached, retried write). */
  async function send(lineKey) {
    if (props.preview || inFlight.has(lineKey)) return false;
    const entry = current[lineKey];
    if (!entry?.dirty) return true;
    const sent = { picked: entry.picked, issue: entry.issue };
    const body = pickSaveBody(untrack(orderId), lineKey, entry, ['issue']);
    inFlight.add(lineKey);
    try {
      const token = await getBearer();
      const data = await saveCardTraderZeroPick(token, body);
      commit(confirmPickEntry(current, lineKey, sent, data?.line));
      setError(lineKey, '');
      return true;
    } catch (err) {
      if (retryableSaveError(err)) return false; // stays dirty: retried on the next load or when back online
      if (current[lineKey] === entry) commit(dropPickEntry(current, lineKey));
      setError(lineKey, `Not saved: ${err.message || 'the server refused this change.'}`);
      return true;
    } finally {
      inFlight.delete(lineKey);
      if (current[lineKey]?.dirty && current[lineKey] !== entry && navigator.onLine !== false) send(lineKey);
    }
  }

  async function flushDirty() {
    for (const entry of dirtyPickEntries(current)) {
      if (!(await send(entry.lineKey))) break;
    }
  }

  onSettled(() => {
    flushDirty();
    window.addEventListener('online', flushDirty);
    return () => window.removeEventListener('online', flushDirty);
  });

  const pickOf = (line) => effectivePick(line, cache());
  const isDone = (line) => lineDone(line, cache());
  const isBusy = (line) => busyKeys().includes(lineKeyOf(line));

  function setIssue(line, issue) {
    commit(setPickEntry(current, line, { issue }));
    send(lineKeyOf(line));
  }

  /**
   * "Mark unavailable": the `missing` report of a line no box can cover, saved
   * through the issue path. It credits no pick — the line stays to pick, and the
   * report is editable and clearable like any other.
   */
  const markUnavailable = (line) => {
    setError(lineKeyOf(line), '');
    setIssue(line, { ...UNAVAILABLE_ISSUE });
  };

  function lineDisplayName(line) {
    return String(line?.name || line?.nameEn || lineKeyOf(line)).trim();
  }

  function pushHistory(keys, direction, text) {
    if (!keys.length) return;
    setUndoStack((stack) => {
      const next = [...stack, { keys: [...keys], direction }];
      return next.length > 20 ? next.slice(next.length - 20) : next;
    });
    setLastText(text || (direction === 'undo' ? 'Undone' : `${keys.length} picked`));
  }

  function batchPickedText(pickedLines, boxKey) {
    const text = `${pickedLines.reduce((sum, line) => sum + lineQuantity(line), 0)} picked`;
    const box = boxKey && groups().find((group) => group.key === boxKey);
    return box && !box.flat ? `${boxTitle(box).short}: ${text}` : text;
  }

  /**
   * Pick (or undo) a whole line. `listingId` is the copy physically taken:
   * empty = the line's own listing; another identical copy = a swap.
   * `options.refresh` defers the list reload so a batch asks for it once;
   * `options.record` lets a batch push one history entry instead of one per line.
   */
  async function runPickCore(line, action, listingId = '', options = {}) {
    const refresh = options.refresh !== false;
    const record = options.record !== false;
    const key = lineKeyOf(line);
    if (pickFlight.has(key)) return { ok: false, key, refresh: false }; // a double click never sends twice
    // Every way in (buttons, drag, keyboard, single image) stops here when the
    // server said that box is taken; the server refuses it anyway.
    if (action === 'pick' && pickTaken(line, listingId)) {
      setError(key, `Not saved: ${pickRefusalMessage(line)}`);
      return { ok: false, key, refresh: false };
    }
    const body = pickActionBody(untrack(order), line, action, listingId);
    // An undo reverses the copies physically picked: the stored picks (or the click just made), never the default box.
    const bodies = action === 'undo'
      ? undoListingIds(line, boxes()[key] ? [boxes()[key].listingId] : []).map((id) => pickActionBody(untrack(order), line, 'undo', id))
      : [body];
    const confirm = (inventory) => {
      const entry = effectivePick(line, current);
      commit({ ...current, [key]: { picked: action === 'undo' ? 0 : lineQuantity(line), issue: entry.issue, dirty: false } });
      setNote(key, inventoryNote({ inventory, action, listingId: body.listingId }, lineCopies(line)));
      setError(key, '');
      setBoxes((map) => {
        const next = { ...map };
        const choice = lineChoices(line).find((option) => option.listingId === body.listingId);
        if (action === 'undo' || body.listingId === body.allocatedListingId) delete next[key];
        else next[key] = { listingId: body.listingId, location: choice?.location || '' };
        return next;
      });
    };
    const recordHistory = () => {
      if (!record) return;
      pushHistory([key], action, action === 'undo' ? 'Undone' : `${lineDisplayName(line)} picked`);
    };
    if (props.preview) {
      const swap = body.listingId !== body.allocatedListingId;
      confirm(action === 'undo' ? 'restored' : swap ? 'swapped' : 'removed');
      recordHistory();
      return { ok: true, key, refresh: false };
    }
    pickFlight.add(key);
    setBusyKeys((keys) => [...keys, key]);
    let sent = 0;
    try {
      const token = await getBearer();
      let data = null;
      for (const send of bodies) {
        data = await saveCardTraderZeroPick(token, send);
        sent += 1;
      }
      confirm(data?.inventory || (action === 'undo' ? 'restored' : 'removed'));
      recordHistory();
      // Other lines' boxes may be taken (or free again) now: the server says which.
      if (refresh) props.onChanged?.();
      return { ok: true, key, refresh: true };
    } catch (err) {
      // A taken box is the one refusal whose advice depends on the list: the
      // picker is told to choose another box only when another box is offered.
      const refusal = err?.body?.code === 'copy_already_picked' ? pickRefusalMessage(line) : pickErrorMessage(err);
      setError(key, `Not saved: ${refusal}`);
      // A box taken or emptied meanwhile, or an undo that reversed only some
      // copies: reload so the taken flags and the copy counts are the server's.
      let needsRefresh = false;
      if (PICK_STALE_CODES.has(err?.body?.code) || sent > 0) needsRefresh = true;
      // A pick of another key form (the same line reloaded as a bare item id): the same reload.
      if (err?.body?.code === 'pick_changed') needsRefresh = true;
      if (refresh && needsRefresh) props.onChanged?.();
      return { ok: false, key, refresh: needsRefresh };
    } finally {
      pickFlight.delete(key);
      setBusyKeys((keys) => keys.filter((other) => other !== key));
    }
  }

  const runPick = (line, action, listingId = '') => runPickCore(line, action, listingId, { refresh: true, record: true });

  /** Pick every pickable line in order; one reload after the last pick. */
  async function pickMany(input = [], boxKey = '') {
    if (batchRunning) return;
    const targets = pickableLines(input, { isDone, isBusy });
    if (!targets.length) return;
    batchRunning = true;
    const total = targets.length;
    let done = 0;
    setBatch({ key: boxKey, done, total });
    const pickedLines = [];
    let needsRefresh = false;
    try {
      for (const line of targets) {
        if (!isDone(line) && !isBusy(line) && !pickTaken(line)) {
          const result = await runPickCore(line, 'pick', '', { refresh: false, record: false });
          if (result.ok) pickedLines.push(line);
          if (result.ok || result.refresh) needsRefresh = true;
        }
        done += 1;
        setBatch({ key: boxKey, done, total });
      }
      if (pickedLines.length) {
        pushHistory(pickedLines.map(lineKeyOf), 'pick', batchPickedText(pickedLines, boxKey));
      }
      if (needsRefresh && !props.preview) props.onChanged?.();
    } finally {
      batchRunning = false;
      setBatch(null);
    }
  }

  /** Reverse the last pick / undo made in this visit, skipping lines changed meanwhile. */
  async function undoLast() {
    if (batchRunning || undoRunning) return;
    const stack = undoStack();
    if (!stack.length) return;
    const entry = stack[stack.length - 1];
    setUndoStack(stack.slice(0, -1));
    const plan = undoPlan(entry, untrack(order).items, { isBusy, pickOf });
    setLastText('Undone');
    if (!plan.length) return;
    undoRunning = true;
    let needsRefresh = false;
    try {
      for (const step of plan) {
        const result = await runPickCore(step.line, step.action, '', { refresh: false, record: false });
        if (result.ok || result.refresh) needsRefresh = true;
      }
      if (needsRefresh && !props.preview) props.onChanged?.();
    } finally {
      undoRunning = false;
    }
  }

  const onPick = (line, listingId = '') => runPick(line, 'pick', listingId);
  const onUndo = (line) => runPick(line, 'undo');
  const setPicked = (line, picked) => {
    if (picked > 0 && !isDone(line)) onPick(line);
    else if (picked === 0 && pickOf(line).picked) onUndo(line);
  };

  /* ---- order ---- */
  const [infoOpen, setInfoOpen] = createSignal(false);
  const [issueKey, setIssueKey] = createSignal('');
  const [swapKey, setSwapKey] = createSignal('');
  // The print list exists only while printing: on screen it doubled the DOM.
  const [printing, setPrinting] = createSignal(false);
  const startPrint = () => { setPrinting(true); flush(); };
  const endPrint = () => setPrinting(false);
  onSettled(() => {
    window.addEventListener('beforeprint', startPrint);
    window.addEventListener('afterprint', endPrint);
    return () => {
      window.removeEventListener('beforeprint', startPrint);
      window.removeEventListener('afterprint', endPrint);
    };
  });

  const match = createMemo(() => pickingOrdersMatch(order().items));
  const ptComparable = () => order().ptPicking?.comparable === true;
  const sortFields = () => props.sortFields || DEFAULT_SORT_FIELDS;
  const sorted = createMemo(() => sortZeroLines(order().items, sortFields()));
  const sort = () => (props.desk.sort === 'pt' && !ptComparable() ? 'box' : props.desk.sort);
  const lines = createMemo(() => quickSort(sorted(), sort()));
  const byGame = () => String(sortFields()[0] || '').startsWith('game.');
  const groupMode = () => (sort() === 'pt' ? 'pt' : sort() === 'box' && byGame() ? 'game' : 'sorted');
  const places = createMemo(() => new Map(lines().map((line, index) => [lineKeyOf(line), index + 1])));
  const lineByKey = (key) => order().items.find((line) => lineKeyOf(line) === key);
  const openLines = () => shownLines().filter((line) => !isDone(line));
  const doneLines = () => shownLines().filter((line) => isDone(line));
  const allGroups = () => groupsFor(lines(), groupMode());
  const openGroups = () => groupsFor(openLines(), groupMode());
  const doneGroups = () => groupsFor(doneLines(), groupMode());
  const units = () => order().items.reduce((sum, line) => sum + lineQuantity(line), 0);
  const pickedUnits = () => order().items.reduce((sum, line) => sum + pickOf(line).picked, 0);
  const issues = () => order().items.filter((line) => pickOf(line).issue).length;
  const ptBin = () => order().ptPicking?.bin || order().items.find((line) => line.powerTools?.bin)?.powerTools.bin || '';
  const view = () => props.view || 'images-vertical';

  /* ---- search ---- */
  const [query, setQuery] = createSignal('');
  const shownLines = createMemo(() => (query().trim() ? lines().filter((line) => lineMatches(line, query())) : lines()));
  const groups = createMemo(() => boxGroups(shownLines(), { mode: groupMode() === 'game' ? 'box' : 'flat' }));
  const openCents = () => openLines().reduce((sum, line) => sum + (Number(line.lineCents) || 0), 0);

  const pointer = createPointerDrag({
    onMove(action) {
      if (!action?.payload?.lineKey || action.from === action.to) return;
      const line = lineByKey(action.payload.lineKey);
      if (line) setPicked(line, action.to === 'picked' ? lineQuantity(line) : 0);
    },
  });
  const hot = (zone) => pointer.view().phase === 'dragging' && pointer.view().over === zone;

  const title = () => [
    `Shipment ${order().code || order().orderId}`,
    order().packingNumber != null ? `packing #${order().packingNumber}` : '',
    order().paidAt ? `merged ${day(order().paidAt)}` : '',
  ].filter(Boolean).join(' · ');

  const rowProps = {
    get places() { return places(); },
    matches: new Set(),
    get errors() { return errors(); },
    get notes() { return notes(); },
    // Only while the line counts as picked: after an undo the stored pick is stale until the reload.
    pickedFromOf: (line) => (pickOf(line).picked > 0 ? pickedFromText(line, boxes()[lineKeyOf(line)] || null) : ''),
    pickOf,
    isDone,
    isBusy,
    onPick,
    onUndo,
    onSwap: (line) => setSwapKey(lineKeyOf(line)),
    onIssue: (line) => setIssueKey(lineKeyOf(line)),
    onUnavailable: markUnavailable,
    onClearIssue: (line) => setIssue(line, null),
  };

  const dropRows = (horizontal) => (
    <>
      <div class="zero-cards-view">
        <DropRow
          {...rowProps}
          title="To pick"
          hint={`${openLines().length} still to pick`}
          groups={openGroups()}
          horizontal={horizontal}
          zoom={props.zoom}
          picked={false}
          zone="pick"
          over={hot('pick')}
          setZone={pointer.setZone}
          onPointerDown={pointer.onPointerDown}
          onPointerMove={pointer.onPointerMove}
          onPointerUp={pointer.onPointerUp}
          onPointerCancel={pointer.onPointerCancel}
        />
        <DropRow
          {...rowProps}
          title="Picked"
          hint={`${doneLines().length} picked`}
          groups={doneGroups()}
          horizontal={horizontal}
          zoom={props.zoom}
          picked
          zone="picked"
          over={hot('picked')}
          setZone={pointer.setZone}
          onPointerDown={pointer.onPointerDown}
          onPointerMove={pointer.onPointerMove}
          onPointerUp={pointer.onPointerUp}
          onPointerCancel={pointer.onPointerCancel}
        />
      </div>
      <Show when={printing()}><ZeroList {...rowProps} groups={allGroups()} printOnly /></Show>
    </>
  );

  const progress = () => ({
    picked: pickedUnits(),
    total: units(),
    value: openCents() ? formatOrderMoney(openCents(), 'EUR') : '',
  });
  const warning = () => (props.powerTools?.ok && match().comparable && !match().equal
    ? {
      text: String(match().mismatches),
      title: `${match().mismatches} card${match().mismatches === 1 ? ' is' : 's are'} in a different place than in Power Tools`,
      run: () => setInfoOpen(true),
    }
    : null);
  const menu = () => [
    { label: 'Print', icon: () => <PrintIcon />, run: () => { startPrint(); window.print(); } },
    { label: 'About this pack', icon: () => <InfoIcon />, run: () => setInfoOpen(true) },
  ];
  const sortOptions = () => QUICK_SORTS.map((entry) => ({
    ...entry,
    label: entry.id === 'box' && !byGame() ? 'Your sort order' : entry.label,
    disabled: entry.id === 'pt' && !ptComparable(),
  }));

  return (
    <div class="zero-pack">
      <PackHead
        title={props.title}
        desk={props.desk}
        said={lastText()}
        progress={progress()}
        warning={warning()}
        canUndo={canUndo()}
        undoOff={Boolean(batch())}
        onUndo={undoLast}
        query={query()}
        onQuery={setQuery}
        sortOptions={sortOptions()}
        menu={menu()}
      />

      <Show when={view() === 'list' || view() === 'images-vertical'}>
        <BoxView
          {...rowProps}
          layout={view() === 'list' ? 'list' : 'grid'}
          groups={groups()}
          zoom={props.zoom}
          batch={batch()}
          empty={query().trim() ? 'No card found' : 'Nothing to pick'}
          onPickMany={pickMany}
        />
        <Show when={printing()}><ZeroList {...rowProps} groups={allGroups()} printOnly /></Show>
      </Show>
      <Show when={view() === 'images-horizontal'}>{dropRows(true)}</Show>
      <Show when={view() === 'single'}>
        <Loading fallback={null}>
        <PickingMode
          inline
          lines={lines()}
          pickOf={pickOf}
          isDone={isDone}
          isBusy={isBusy}
          noteOf={(line) => notes()[lineKeyOf(line)]}
          errorOf={(line) => errors()[lineKeyOf(line)]}
          onSetPicked={setPicked}
          onPick={onPick}
          onUnavailable={markUnavailable}
          onIssue={(line) => setIssueKey(lineKeyOf(line))}
          onClearIssue={(line) => setIssue(line, null)}
          pickedFromOf={rowProps.pickedFromOf}
          onClose={() => {}}
        />
        </Loading>
        <Show when={printing()}><ZeroList {...rowProps} groups={allGroups()} printOnly /></Show>
      </Show>

      <Show when={canUndo()}>
        <div class="zb-undo-bar">
          <span>{lastText()}</span>
          <button type="button" class="zb-pill" disabled={Boolean(batch())} onClick={undoLast}><UndoIcon size={18} />Undo</button>
        </div>
      </Show>

      <Show when={infoOpen()}>
        <Loading fallback={null}>
          <PackInfoDialog
            title={title()}
            order={order()}
            bin={ptBin()}
            match={props.powerTools?.ok ? match() : null}
            units={units()}
            issues={issues()}
            onClose={() => setInfoOpen(false)}
          />
        </Loading>
      </Show>
      <Show when={issueKey() && lineByKey(issueKey())}>
        {(line) => (
          <Loading fallback={null}><IssueDialog
            line={line()}
            issue={pickOf(line()).issue}
            onSave={(issue) => { setIssue(line(), issue); setIssueKey(''); }}
            onClear={() => { setIssue(line(), null); setIssueKey(''); }}
            onClose={() => setIssueKey('')}
          /></Loading>
        )}
      </Show>
      <Show when={swapKey() && lineByKey(swapKey())}>
        {(line) => {
          const chooser = () => pickChoices(line(), { enabled: true });
          return (
            <Loading fallback={null}><SwapDialog
              line={line()}
              copies={chooser().offers}
              notice={chooser().notice}
              busy={isBusy(line())}
              onChoose={(listingId) => { setSwapKey(''); onPick(line(), listingId); }}
              onClose={() => setSwapKey('')}
            /></Loading>
          );
        }}
      </Show>
    </div>
  );
}
