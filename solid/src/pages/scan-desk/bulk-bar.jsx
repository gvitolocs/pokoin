import { createEffect, createMemo, createSignal, For, Show } from 'solid-js';
import { CONDITIONS, FINISHES, LANGUAGES } from '@market/scan-model.js';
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
  pricing: UNCHANGED,
});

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

/** A label, its "Mixed" mark, and the select under it. */
function BulkChoice(props) {
  return (
    <label class={['sd-field', 'scan-bulk-field', { 'is-staged': Boolean(props.value) }]}>
      <span>
        {props.label}
        <Show when={props.mixed}><em class="scan-bulk-mixed" title="The selected cards do not all hold the same value">Mixed</em></Show>
      </span>
      <select
        value={props.value}
        aria-label={`${props.label} for the selected cards`}
        disabled={props.disabled}
        onChange={(event) => props.onChange(event.currentTarget.value)}
      >
        <option value="">{props.firstLabel}</option>
        <For each={props.options}>{(option) => <option value={option.value}>{option.label}</option>}</For>
      </select>
    </label>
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
  let flagsMenu;
  const set = (key, value) => setForm((current) => ({ ...current, [key]: value }));
  const idle = () => props.busy === true;
  const noPick = () => props.picked.size === 0;
  const disabled = () => idle() || noPick();
  const plan = createMemo(() => bulkEdits(props.rows, props.picked, form()));
  const changedCards = () => plan().changedRows.reduce((sum, row) => sum + (Number(row.quantity) || 0), 0);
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
  const applyTitle = () => {
    if (idle()) return 'This change is still on its way';
    if (noPick()) return 'Select at least one card first';
    if (changedCards()) return 'Change the selected cards in one step — one undo brings the old values back';
    return form().condition === UNCHANGED
      && form().language === UNCHANGED
      && form().foilState === UNCHANGED
      && form().location === UNCHANGED
      && form().pricing === UNCHANGED
      && !flagsHeld()
      ? 'Set at least one field first'
      : 'The selected cards already hold these values';
  };
  const apply = async () => {
    const { edits, undo } = plan();
    if (!edits.length || idle()) return;
    // A write the server refused leaves the form as the seller set it.
    if (await props.onApply({ edits, undo })) setForm(emptyForm());
  };

  createEffect(flagsOpen, (open) => {
    if (!open) return undefined;
    const onDoc = (event) => {
      if (flagsMenu && !flagsMenu.contains(event.target)) setFlagsOpen(false);
    };
    document.addEventListener('mousedown', onDoc);
    return () => document.removeEventListener('mousedown', onDoc);
  });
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
      setForm(emptyForm());
    }
    return undefined;
  });

  return (
    <>
      <BulkChoice
        label="Cond"
        firstLabel="Keep"
        mixed={mixed('condition')}
        disabled={disabled()}
        value={fieldText('condition')}
        options={CONDITIONS.map((code) => ({ value: code, label: code }))}
        onChange={(next) => set('condition', next ? next : UNCHANGED)}
      />
      <BulkChoice
        label="Lang"
        firstLabel="Keep"
        mixed={mixed('language')}
        disabled={disabled()}
        value={fieldText('language')}
        options={LANGUAGES.map((code) => ({ value: code, label: code }))}
        onChange={(next) => set('language', next ? next : UNCHANGED)}
      />
      <BulkChoice
        label="Finish"
        firstLabel="Keep"
        mixed={mixed('foilState')}
        disabled={disabled()}
        value={fieldText('foilState')}
        options={FINISHES}
        onChange={(next) => set('foilState', next ? next : UNCHANGED)}
      />
      <div ref={(el) => { flagsMenu = el; }} class={['scan-bulk-flags', { 'is-staged': flagsHeld() > 0 }]}>
        <button
          type="button"
          class="btn ghost"
          aria-haspopup="dialog"
          aria-expanded={String(flagsOpen())}
          disabled={disabled()}
          title={flagsHeld() ? `${flagsHeld()} flag${flagsHeld() === 1 ? '' : 's'} set` : 'Set a flag on the selected cards'}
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
      <label class={['sd-field', 'scan-bulk-field', 'scan-bulk-location', { 'is-staged': form().location !== UNCHANGED }]}>
        <span>Loc</span>
        <input
          value={fieldText('location')}
          aria-label="Box for the selected cards"
          title="One box for all of them — each card still gets its own slot inside it. Empty leaves it as it is."
          maxlength={64}
          autocomplete="off"
          disabled={disabled()}
          placeholder="Keep"
          onInput={(event) => {
            const next = event.currentTarget.value;
            set('location', next.trim() ? next : UNCHANGED);
          }}
          onKeyDown={(event) => {
            if (event.key === 'Enter') event.currentTarget.blur();
          }}
        />
      </label>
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
