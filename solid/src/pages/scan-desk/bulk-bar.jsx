import { createEffect, createMemo, createSignal, For, onCleanup, Show, untrack } from 'solid-js';
import { indexToStackPos, STACK_SIZES, stackPosToIndex } from '@market/scan-model.js';
import { ScanConditionPicker, ScanFlagPicker, ScanRarityPicker } from './pickers.jsx';
import { bulkEdits, UNCHANGED } from '@market/scan-artwork-versions.js';
import { FIELD_LABEL } from './version-sets.js';
import { pricingChoicePatch, pricingOptions } from './pricing.js';

/** The Pricing select's first slot; the batch select's own "no choice" value stays "". */
const PRICING_UNCHANGED = 'unchanged';

/** Every field left exactly as the picked rows hold it. */
const emptyForm = () => ({
  condition: UNCHANGED,
  language: UNCHANGED,
  foilState: UNCHANGED,
  firstEdition: UNCHANGED,
  signed: UNCHANGED,
  altered: UNCHANGED,
  location: UNCHANGED,
  stackSize: UNCHANGED,
  stack: UNCHANGED,
  startPosition: UNCHANGED,
  pricing: UNCHANGED,
});

const BULK_STACK_CHIPS = [1, 10, 25, 50, 100].filter((n) => STACK_SIZES.includes(n));

function clampBulkInt(raw, max = 9999) {
  const n = Math.trunc(Number(String(raw ?? '').replace(/[^0-9]/g, '')));
  if (!Number.isFinite(n) || n < 1) return 1;
  return Math.min(max, n);
}

function bulkBoxMatches(boxes, query) {
  const q = String(query || '').trim().toLowerCase();
  const list = Array.isArray(boxes) ? boxes : [];
  if (!q) return list.slice(0, 8);
  return list.filter((name) => name.toLowerCase().includes(q)).slice(0, 8);
}

/**
 * A Pricing select's value as one row's pricing patch — the shape
 * `rowPricingPatch` writes for the same choice in the pricer pop-up: a group, a
 * strategy, or "No pricing" (the row holds no group or strategy of its own).
 */
const rowPricingOfChoice = (value) => {
  if (value === PRICING_UNCHANGED) return UNCHANGED;
  const choice = pricingChoicePatch(value);
  if (choice.pricingGroupId) return { groupId: choice.pricingGroupId };
  if (choice.pricingStrategyId) return { strategyId: choice.pricingStrategyId };
  return { none: true };
};

/** The patch back as the select's value, so the field shows what it set. */
const choiceOfRowPricing = (patch) => {
  if (patch === UNCHANGED) return PRICING_UNCHANGED;
  if (patch?.groupId) return `group:${patch.groupId}`;
  if (patch?.strategyId) return `strategy:${patch.strategyId}`;
  return '';
};

const FLAG_FIELDS = ['firstEdition', 'signed', 'altered'];

const TRISTATE = [
  { label: 'Unchanged', value: UNCHANGED, tone: 'is-unchanged' },
  { label: 'On', value: true, tone: 'is-on' },
  { label: 'Off', value: false, tone: 'is-off' },
];

/** Unchanged / On / Off for one flag. */
function TriStateFlag(props) {
  return (
    <div class={`sd-seg scan-bulk-tri flag-${props.field || ''}`} role="group" aria-label={props.label}>
      <For each={TRISTATE}>
        {(state) => (
          <button
            type="button"
            class={[state.tone, { on: props.value === state.value }]}
            aria-pressed={String(props.value === state.value)}
            disabled={props.disabled}
            onClick={() => props.onChange(state.value)}
          >
            {state.label}
          </button>
        )}
      </For>
    </div>
  );
}

/**
 * The bulk edit toolbar inside the pick bar: set the same attribute across the
 * picked cards in one step. Each field starts "Unchanged", so nothing is written
 * until the seller sets one, and a field the picked cards do not all share shows
 * "Mixed" beside its label.
 * `rows` are the live queue rows and `picked` the ticked ids; `showPricing`
 * (listing for sale) adds the Pricing choice, which a collection batch has no
 * column for; `busy` is one request in flight. `onApply` receives the edits with
 * their undo and answers only once they landed — the form then goes back to
 * Unchanged and the selection stays.
 */
export function BulkEditBar(props) {
  const [form, setForm] = createSignal(emptyForm());
  const [flagsOpen, setFlagsOpen] = createSignal(false);
  const [locOpen, setLocOpen] = createSignal(false);
  const [locDraft, setLocDraft] = createSignal('');
  const [locCursorBusy, setLocCursorBusy] = createSignal(false);
  let flagsMenu;
  let locMenu;
  let locResolveSeq = 0;
  const set = (key, value) => setForm((current) => ({ ...current, [key]: value }));
  const idle = () => props.busy === true;
  const noPick = () => props.picked.size === 0;
  const disabled = () => idle() || noPick();
  const plan = createMemo(() => bulkEdits(props.rows, props.picked, form()));
  const changedCards = () => plan().changedRows.reduce((sum, row) => sum + (Number(row.quantity) || 0), 0);
  const pickedCards = createMemo(() => {
    let total = 0;
    for (const row of props.rows || []) {
      if (props.picked.has(row.id) && row.status === 'active') total += Math.max(1, Number(row.quantity) || 1);
    }
    return total;
  });
  const pricingList = createMemo(() => pricingOptions(props.pricing, {}, props.currencyCtx));
  /** Whether the picked cards hold more than one value of a field. */
  const mixed = (key) => {
    const seen = new Set();
    for (const row of props.rows) {
      if (!props.picked.has(row.id) || row.status !== 'active') continue;
      seen.add(String(row[key] ?? ''));
    }
    return seen.size > 1;
  };
  const flagsHeld = () => FLAG_FIELDS.filter((field) => form()[field] !== UNCHANGED).length;
  const fieldText = (key) => (form()[key] === UNCHANGED ? '' : String(form()[key] ?? ''));
  const locMode = () => {
    const loc = form().location;
    if (loc === UNCHANGED) return 'keep';
    return loc === '' ? 'clear' : 'set';
  };
  const defaultStackSize = () => Math.max(1, Math.trunc(Number(props.defaults?.stackSize)) || 1);
  const activeStackSize = () => (form().stackSize === UNCHANGED ? defaultStackSize() : form().stackSize);
  const activeStack = () => (form().stack === UNCHANGED ? 1 : form().stack);
  const activePos = () => (activeStackSize() === 1 ? 1 : Math.min(activeStackSize(), form().startPosition === UNCHANGED ? 1 : form().startPosition));
  const locButtonLabel = () => {
    if (locMode() === 'clear') return 'No location';
    if (locMode() === 'set') {
      const box = String(form().location || '').trim();
      const sz = activeStackSize();
      const st = activeStack();
      const pos = activePos();
      const suffix = sz > 1 ? `·${st}·${pos}` : (st > 1 ? `·${st}` : '');
      const full = `${box}${suffix}`;
      return full.length > 16 ? `${full.slice(0, 15)}…` : full;
    }
    return 'Location';
  };
  const locPreview = () => {
    if (locMode() !== 'set') return '';
    const box = String(form().location || '').trim();
    if (!box) return '';
    const n = Math.max(1, pickedCards());
    const sz = activeStackSize();
    const startAbs = stackPosToIndex(activeStack(), activePos(), sz);
    const endAbs = startAbs + n - 1;
    const s = indexToStackPos(startAbs, sz);
    const e = indexToStackPos(endAbs, sz);
    const first = sz > 1 ? `${box}·${s.stack}·${s.position}` : `${box}·${s.stack}`;
    if (n === 1) return `1 card → ${first}`;
    const last = sz > 1
      ? (e.stack === s.stack ? `${e.position}` : `${e.stack}·${e.position}`)
      : `${e.stack}`;
    return `${n} cards → ${first}–${last}`;
  };
  const setLocKeep = () => {
    locResolveSeq += 1;
    setLocCursorBusy(false);
    setLocDraft('');
    setForm((current) => ({
      ...current,
      location: UNCHANGED,
      stackSize: UNCHANGED,
      stack: UNCHANGED,
      startPosition: UNCHANGED,
    }));
  };
  const setLocClear = () => {
    locResolveSeq += 1;
    setLocCursorBusy(false);
    setLocDraft('');
    setForm((current) => ({
      ...current,
      location: '',
      stackSize: UNCHANGED,
      stack: UNCHANGED,
      startPosition: UNCHANGED,
    }));
  };
  const applyBoxSelection = (rawBox, { resolve = false } = {}) => {
    const clean = String(rawBox || '').trim().slice(0, 64);
    setLocDraft(rawBox);
    if (!clean) {
      setForm((current) => ({
        ...current,
        location: UNCHANGED,
        stackSize: UNCHANGED,
        stack: UNCHANGED,
        startPosition: UNCHANGED,
      }));
      return;
    }
    const sz = activeStackSize();
    setForm((current) => ({
      ...current,
      location: clean,
      stackSize: current.stackSize === UNCHANGED ? sz : current.stackSize,
      stack: current.stack === UNCHANGED ? 1 : current.stack,
      startPosition: current.startPosition === UNCHANGED ? 1 : current.startPosition,
    }));
    if (resolve && typeof props.resolveBoxCursor === 'function') {
      const seq = ++locResolveSeq;
      setLocCursorBusy(true);
      void props.resolveBoxCursor(clean, sz).then((cursor) => {
        if (seq !== locResolveSeq) return;
        setLocCursorBusy(false);
        if (!cursor) return;
        setForm((current) => (current.location === clean
          ? {
            ...current,
            stackSize: cursor.stackSize,
            stack: cursor.stack,
            startPosition: cursor.startPosition,
          }
          : current));
      });
    }
  };
  const setLocStackSize = (nextSize) => {
    const sz = clampBulkInt(nextSize, 9999);
    setForm((current) => ({
      ...current,
      stackSize: sz,
      startPosition: sz === 1 ? 1 : Math.min(sz, current.startPosition === UNCHANGED ? 1 : current.startPosition),
    }));
  };
  const boxList = () => bulkBoxMatches(props.boxes, locDraft());
  const applyTitle = () => {
    if (idle()) return 'This change is still on its way';
    if (noPick()) return 'Select at least one card first';
    if (changedCards()) return 'Change the selected cards in one step — one undo brings the old values back';
    return form().condition === UNCHANGED
      && form().language === UNCHANGED
      && form().foilState === UNCHANGED
      && form().location === UNCHANGED
      && form().stackSize === UNCHANGED
      && form().stack === UNCHANGED
      && form().startPosition === UNCHANGED
      && form().pricing === UNCHANGED
      && !flagsHeld()
      ? 'Set at least one field first'
      : 'The selected cards already hold these values';
  };
  const apply = async () => {
    const { edits, undo } = plan();
    if (!edits.length || idle()) return;
    // A write the server refused leaves the form as the seller set it.
    if (await props.onApply({ edits, undo })) {
      setForm(emptyForm());
      setLocDraft('');
      setLocOpen(false);
      setFlagsOpen(false);
    }
  };

  createEffect(flagsOpen, (open) => {
    if (!open) return undefined;
    const onDoc = (event) => {
      if (flagsMenu && !flagsMenu.contains(event.target)) setFlagsOpen(false);
    };
    document.addEventListener('mousedown', onDoc);
    return () => document.removeEventListener('mousedown', onDoc);
  });
  createEffect(locOpen, (open) => {
    if (!open) return undefined;
    const onDoc = (event) => {
      if (locMenu && !locMenu.contains(event.target)) setLocOpen(false);
    };
    document.addEventListener('mousedown', onDoc);
    return () => document.removeEventListener('mousedown', onDoc);
  });
  // The desk counts either popover as a modal: no row hotkey may land behind it,
  // and its Escape closes the popover instead of throwing the selection away.
  createEffect(() => flagsOpen() || locOpen(), (open) => {
    props.onPopoversChange?.(open);
  });
  // A batch that closes takes this bar with it: the release has to come from here,
  // because no further report will ever say false.
  onCleanup(() => props.onPopoversChange?.(false));
  props.api?.({
    closePopovers: () => {
      setFlagsOpen(false);
      setLocOpen(false);
    },
  });
  // The handle belongs to this bar: the desk must not command a control that left with the batch.
  onCleanup(() => untrack(() => props.api?.(null)));
  // A batch moved to the collection has no price to set for a card: a choice
  // still in the form would be written from behind a hidden field.
  createEffect(() => props.showPricing, (show) => {
    if (show) return undefined;
    setForm((current) => (current.pricing === UNCHANGED ? current : { ...current, pricing: UNCHANGED }));
    return undefined;
  });

  createEffect(noPick, (empty) => {
    if (empty) {
      setFlagsOpen(false);
      setLocOpen(false);
      setLocDraft('');
      setForm(emptyForm());
    }
    return undefined;
  });

  return (
    <>
      <div class={['sd-field', 'scan-bulk-field', { 'is-staged': Boolean(fieldText('condition')) }]}>
        <span>
          Cond
          <Show when={mixed('condition')}><em class="scan-bulk-mixed" title="The selected cards do not all hold the same value">Mixed</em></Show>
        </span>
        <ScanConditionPicker
          value={fieldText('condition')}
          keepLabel="Keep"
          disabled={disabled()}
          triggerClass="scan-bulk-picker-btn"
          ariaLabel="Cond for the selected cards"
          onChange={(next) => set('condition', next ? next : UNCHANGED)}
        />
      </div>
      <div class={['sd-field', 'scan-bulk-field', { 'is-staged': Boolean(fieldText('language')) }]}>
        <span>
          Lang
          <Show when={mixed('language')}><em class="scan-bulk-mixed" title="The selected cards do not all hold the same value">Mixed</em></Show>
        </span>
        <ScanFlagPicker
          value={fieldText('language')}
          keepLabel="Keep"
          disabled={disabled()}
          triggerClass="scan-bulk-picker-btn"
          ariaLabel="Lang for the selected cards"
          onChange={(next) => set('language', next ? next : UNCHANGED)}
        />
      </div>
      <div class={['sd-field', 'scan-bulk-field', { 'is-staged': Boolean(fieldText('foilState')) }]}>
        <span>
          Rarity
          <Show when={mixed('foilState')}><em class="scan-bulk-mixed" title="The selected cards do not all hold the same value">Mixed</em></Show>
        </span>
        <ScanRarityPicker
          value={fieldText('foilState')}
          game={props.game}
          keepLabel="Keep"
          disabled={disabled()}
          triggerClass="scan-bulk-picker-btn"
          ariaLabel="Rarity for the selected cards"
          onChange={(next) => set('foilState', next ? next : UNCHANGED)}
        />
      </div>
      <div
        ref={(el) => { flagsMenu = el; }}
        class={['scan-bulk-flags', { 'is-staged': flagsHeld() > 0 }]}
        onKeyDown={(e) => {
          if (e.key !== 'Escape' || !flagsOpen()) return;
          e.preventDefault();
          e.stopPropagation();
          setFlagsOpen(false);
        }}
      >
        <button
          type="button"
          class="btn ghost"
          aria-haspopup="dialog"
          aria-expanded={String(flagsOpen())}
          disabled={disabled()}
          title={noPick() ? 'Select at least one card first' : (flagsHeld() ? `${flagsHeld()} flag${flagsHeld() === 1 ? '' : 's'} set` : 'Set a flag on the selected cards')}
          onClick={() => setFlagsOpen((open) => !open)}
        >
          Flags
          <Show when={flagsHeld()} fallback={<em class="scan-bulk-caret" aria-hidden="true">▾</em>}>
            <b class="scan-bulk-held">{flagsHeld()}</b>
          </Show>
        </button>
        <Show when={flagsOpen()}>
          <div class="scan-bulk-menu" role="dialog" aria-label="Flags to set on the selected cards">
            <For each={FLAG_FIELDS}>
              {(field) => (
                <div class="scan-bulk-flag-row">
                  <span>{FIELD_LABEL[field]}</span>
                  <TriStateFlag
                    field={field}
                    label={FIELD_LABEL[field]}
                    value={form()[field]}
                    disabled={disabled()}
                    onChange={(next) => set(field, next)}
                  />
                </div>
              )}
            </For>
            <p class="scan-bulk-menu-help">Unchanged leaves a flag as each card has it.</p>
          </div>
        </Show>
      </div>
      <div
        ref={(el) => { locMenu = el; }}
        class={['scan-bulk-loc', { 'is-staged': locMode() !== 'keep' }]}
        onKeyDown={(e) => {
          if (e.key !== 'Escape' || !locOpen()) return;
          e.preventDefault();
          e.stopPropagation();
          setLocOpen(false);
        }}
      >
        <button
          type="button"
          class={['btn ghost scan-bulk-loc-btn', { 'is-set': locMode() === 'set', 'is-clear': locMode() === 'clear', 'is-staged': locMode() !== 'keep' }]}
          aria-haspopup="dialog"
          aria-expanded={String(locOpen())}
          disabled={disabled()}
          title={noPick()
            ? 'Select at least one card first'
            : (locMode() === 'set'
              ? `Move selected cards to ${form().location}`
              : (locMode() === 'clear' ? 'Clear location on selected cards' : 'Set box and stack/slot for selected cards'))}
          onClick={() => setLocOpen((open) => !open)}
        >
          <span>{locButtonLabel()}</span>
          <em class="scan-bulk-caret" aria-hidden="true">▾</em>
        </button>
        <Show when={locOpen()}>
          <div class="scan-bulk-menu scan-bulk-loc-menu" role="dialog" aria-label="Location for the selected cards">
            <div class="sd-seg scan-bulk-loc-modes" role="group" aria-label="Location mode">
              <button type="button" class={locMode() === 'keep' ? 'on' : ''} onClick={setLocKeep}>Keep</button>
              <button
                type="button"
                class={locMode() === 'set' ? 'on' : ''}
                onClick={() => {
                  const seed = locDraft().trim() || props.defaults?.location || (props.boxes || [])[0] || '';
                  if (seed) applyBoxSelection(seed, { resolve: true });
                }}
              >
                Set box
              </button>
              <button type="button" class={locMode() === 'clear' ? 'on' : ''} onClick={setLocClear}>No location</button>
            </div>
            <label class="scan-bulk-loc-input">
              <span>Box</span>
              <input
                value={locDraft()}
                maxlength={64}
                autocomplete="off"
                placeholder="Pick or type a box…"
                onInput={(event) => applyBoxSelection(event.currentTarget.value)}
                onBlur={() => {
                  const clean = locDraft().trim();
                  if (clean) applyBoxSelection(clean, { resolve: true });
                }}
                onKeyDown={(event) => {
                  if (event.key === 'Enter') {
                    event.preventDefault();
                    const clean = locDraft().trim();
                    if (clean) applyBoxSelection(clean, { resolve: true });
                  } else if (event.key === 'Escape') {
                    // Close the box popover; the queue keeps its selection and
                    // every edit staged in this bar (P0-WEB-3).
                    event.preventDefault();
                    event.stopPropagation();
                    setLocOpen(false);
                  }
                }}
              />
            </label>
            <Show when={boxList().length || locMode() !== 'clear'}>
              <div class="scan-bulk-boxes" role="listbox" aria-label="Locations">
                <button
                  type="button"
                  role="option"
                  class={['scan-bulk-box-chip', 'is-none', { on: locMode() === 'clear' }]}
                  onClick={setLocClear}
                >
                  No location
                </button>
                <For each={boxList()}>
                  {(box) => (
                    <button
                      type="button"
                      role="option"
                      class={['scan-bulk-box-chip', { on: locMode() === 'set' && String(form().location || '').toLowerCase() === box.toLowerCase() }]}
                      onClick={() => applyBoxSelection(box, { resolve: true })}
                    >
                      {box}
                    </button>
                  )}
                </For>
              </div>
            </Show>
            <Show when={locMode() === 'set'}>
              <div class="scan-bulk-stack">
                <div class="scan-bulk-stack-head">
                  <span>Cards / stack</span>
                  <div class="scan-bulk-stack-chips" role="group" aria-label="Common stack sizes">
                    <For each={BULK_STACK_CHIPS}>
                      {(n) => (
                        <button
                          type="button"
                          class={activeStackSize() === n ? 'on' : ''}
                          onClick={() => setLocStackSize(n)}
                        >
                          {n === 1 ? '1' : n}
                        </button>
                      )}
                    </For>
                  </div>
                </div>
                <div class="scan-bulk-stack-nums">
                  <label>
                    <span>Size</span>
                    <input
                      inputmode="numeric"
                      value={String(activeStackSize())}
                      aria-label="Cards per stack"
                      onInput={(e) => setLocStackSize(e.currentTarget.value)}
                    />
                  </label>
                  <label class="is-stack">
                    <span>Stack</span>
                    <input
                      inputmode="numeric"
                      value={String(activeStack())}
                      aria-label="Starting stack"
                      onInput={(e) => set('stack', clampBulkInt(e.currentTarget.value, 9999))}
                    />
                  </label>
                  <Show when={activeStackSize() > 1}>
                    <label class="is-pos">
                      <span>Pos</span>
                      <input
                        inputmode="numeric"
                        value={String(activePos())}
                        aria-label="Starting position in stack"
                        onInput={(e) => set('startPosition', clampBulkInt(e.currentTarget.value, activeStackSize()))}
                      />
                    </label>
                  </Show>
                </div>
                <p class="scan-bulk-loc-preview">
                  {locCursorBusy() ? 'Checking next free slot…' : locPreview()}
                </p>
              </div>
            </Show>
            <Show when={locMode() === 'clear'}>
              <p class="scan-bulk-menu-help">Clears the box and slot from the selected cards.</p>
            </Show>
            <Show when={locMode() === 'keep'}>
              <p class="scan-bulk-menu-help">Leaves each selected card in its current box and slot.</p>
            </Show>
            <button type="button" class="btn ghost scan-bulk-loc-done" onClick={() => setLocOpen(false)}>Done</button>
          </div>
        </Show>
      </div>
      <Show when={props.showPricing}>
        <label class={['sd-field', 'scan-bulk-field', 'scan-bulk-pricing', { 'is-staged': form().pricing !== UNCHANGED }]}>
          <span>Pricing</span>
          <select
            value={choiceOfRowPricing(form().pricing)}
            aria-label="Pricing for the selected cards"
            disabled={disabled()}
            onChange={(event) => set('pricing', rowPricingOfChoice(event.currentTarget.value))}
          >
            <option value={PRICING_UNCHANGED}>Keep</option>
            <Show when={pricingList().groups.length}>
              <optgroup label="Add to a group">
                <For each={pricingList().groups}>{(option) => <option value={option.value}>{option.label}</option>}</For>
              </optgroup>
            </Show>
            <Show when={pricingList().strategies.length}>
              <optgroup label="Price once with a strategy">
                <For each={pricingList().strategies}>{(option) => <option value={option.value}>{option.label}</option>}</For>
              </optgroup>
            </Show>
            <option value="" title="No group and no strategy: these cards keep the price they hold">No pricing</option>
          </select>
        </label>
      </Show>
      <button
        type="button"
        class="btn scan-bulk-apply"
        disabled={!changedCards() || disabled()}
        title={applyTitle()}
        onClick={apply}
      >
        {idle() ? 'Applying…' : changedCards() > 0 ? `Apply (${changedCards()})` : 'Apply'}
      </button>
    </>
  );
}
