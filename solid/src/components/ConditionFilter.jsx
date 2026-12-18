import { createEffect, createMemo, createSignal, For, Show } from 'solid-js';
import { Portal } from '@solidjs/web';
import '@market/condition-filter.css';
import {
  CONDITION_GRADES,
  conditionFilterSummary,
  conditionGradeLabel,
  conditionGradeTone,
  conditionRangeBounds,
  isConditionFilterActive,
  normalizeConditionSelection,
  selectConditionRange,
  toggleConditionGrade,
} from '@market/condition-filter.js';

const PRESETS = [
  { id: 'all', label: 'All', range: ['NM', 'Poor'] },
  { id: 'nm-sp', label: 'NM–SP', range: ['NM', 'SP'] },
  { id: 'sp-mp', label: 'SP–MP', range: ['SP', 'MP'] },
  { id: 'mp-poor', label: 'MP–Poor', range: ['MP', 'Poor'] },
];

/**
 * Dual-mode multi-condition & condition-range filter popover shared by
 * Scan Desk (`/inventory/scan`) and MyPokoin Live Listings (`/mypokoin`).
 *
 * Renders its popover in a `<Portal>` positioned via `getBoundingClientRect()`
 * so ancestor `overflow-x: auto` containers (like `.scan-toolbar`) never clip it.
 */
export default function ConditionFilter(props) {
  const [open, setOpen] = createSignal(false);
  const [pos, setPos] = createSignal({ top: 0, left: 0 });
  let triggerRef = null;
  let menuRef = null;

  const selected = createMemo(() => normalizeConditionSelection(props.value));
  const active = createMemo(() => isConditionFilterActive(selected()));
  const bounds = createMemo(() => conditionRangeBounds(selected()));
  const emptyLabel = () => (props.emptyLabel || (props.compact ? 'Cond' : 'Any condition'));
  const summary = createMemo(() => conditionFilterSummary(selected(), { emptyLabel: emptyLabel() }));
  const counts = () => props.counts || {};

  function updatePosition() {
    if (!triggerRef) return;
    const rect = triggerRef.getBoundingClientRect();
    const menuWidth = 286;
    const pad = 12;
    const maxLeft = Math.max(pad, window.innerWidth - menuWidth - pad);
    const left = Math.min(Math.max(pad, rect.left), maxLeft);
    const estHeight = 224;
    const spaceBelow = window.innerHeight - rect.bottom;
    const top = spaceBelow < estHeight && rect.top > estHeight
      ? Math.max(pad, rect.top - estHeight - 6)
      : rect.bottom + 6;
    setPos({ top: Math.round(top), left: Math.round(left) });
  }

  createEffect(open, (isOpen) => {
    if (!isOpen) return undefined;
    updatePosition();
    const onPointerDown = (event) => {
      if (triggerRef?.contains(event.target) || menuRef?.contains(event.target)) return;
      setOpen(false);
    };
    const onKeyDown = (event) => {
      if (event.key === 'Escape') {
        setOpen(false);
        triggerRef?.focus();
      }
    };
    const onReposition = () => updatePosition();
    document.addEventListener('mousedown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    window.addEventListener('resize', onReposition);
    window.addEventListener('scroll', onReposition, true);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('resize', onReposition);
      window.removeEventListener('scroll', onReposition, true);
    };
  });

  const isGradeOn = (grade) => {
    const cur = selected();
    return !cur.length || cur.includes(grade);
  };

  const onRangeMinInput = (event) => {
    const raw = Number.parseInt(event.currentTarget.value, 10);
    const { toIdx } = bounds();
    const nextFrom = Math.min(Math.max(0, raw), toIdx);
    props.onChange?.(selectConditionRange(CONDITION_GRADES[nextFrom], CONDITION_GRADES[toIdx]));
  };

  const onRangeMaxInput = (event) => {
    const raw = Number.parseInt(event.currentTarget.value, 10);
    const { fromIdx } = bounds();
    const nextTo = Math.max(Math.min(CONDITION_GRADES.length - 1, raw), fromIdx);
    props.onChange?.(selectConditionRange(CONDITION_GRADES[fromIdx], CONDITION_GRADES[nextTo]));
  };

  const rangeFillStyle = () => {
    const { fromIdx, toIdx } = bounds();
    const max = CONDITION_GRADES.length - 1;
    const leftPct = (fromIdx / max) * 100;
    const widthPct = ((toIdx - fromIdx) / max) * 100;
    return { left: `${leftPct}%`, width: `${widthPct}%` };
  };

  const presetMatches = (preset) => {
    const want = selectConditionRange(preset.range[0], preset.range[1]);
    const cur = selected();
    return cur.length === want.length && cur.every((g, i) => g === want[i]);
  };

  const clear = (event) => {
    event?.stopPropagation?.();
    props.onChange?.([]);
  };

  return (
    <div class={['cond-filter', { 'is-compact': Boolean(props.compact), 'is-open': open(), 'has-value': active() }]}>
      <button
        ref={(el) => { triggerRef = el; }}
        type="button"
        class="cond-filter-btn"
        aria-haspopup="dialog"
        aria-expanded={String(open())}
        aria-label={props.ariaLabel || `Filter by condition: ${summary()}`}
        title={active() ? `Condition filter: ${summary()}` : 'Filter by condition or condition range'}
        onClick={() => setOpen((v) => !v)}
      >
        <Show when={active()}>
          <span class="cond-filter-dots" aria-hidden="true">
            <For each={selected().slice(0, 3)}>
              {(grade) => <i class={`is-${conditionGradeTone(grade)}`} />}
            </For>
          </span>
        </Show>
        <span class="cond-filter-label">{summary()}</span>
        <Show when={active()}>
          <span
            class="cond-filter-clear"
            role="button"
            tabIndex={-1}
            aria-label="Clear condition filter"
            title="Clear condition filter"
            onMouseDown={(event) => event.preventDefault()}
            onClick={clear}
          >
            ×
          </span>
        </Show>
        <svg class="cond-filter-caret" viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M6 9l6 6 6-6" />
        </svg>
      </button>

      <Show when={open()}>
        <Portal mount={document.body}>
          <div
            ref={(el) => { menuRef = el; }}
            class="cond-filter-menu"
            role="dialog"
            aria-label="Filter by condition"
            style={{ top: `${pos().top}px`, left: `${pos().left}px` }}
          >
            <div class="cond-filter-head">
              <span>Condition</span>
              <Show
                when={active()}
                fallback={<span class="cond-filter-meta">All grades</span>}
              >
                <button type="button" class="cond-filter-reset" onClick={clear}>
                  Reset
                </button>
              </Show>
            </div>

            <div class="cond-filter-chips" role="group" aria-label="Toggle individual conditions">
              <For each={CONDITION_GRADES}>
                {(grade) => {
                  const tone = conditionGradeTone(grade);
                  const count = () => Number(counts()[grade] ?? 0);
                  const on = () => isGradeOn(grade);
                  const pickedExplicit = () => active() && selected().includes(grade);
                  return (
                    <button
                      type="button"
                      class={[
                        'cond-chip-btn',
                        `is-${tone}`,
                        { on: on(), 'is-picked': pickedExplicit(), 'is-zero': count() === 0 },
                      ]}
                      aria-pressed={String(on())}
                      title={`${conditionGradeLabel(grade)} (${count()})`}
                      onClick={() => props.onChange?.(toggleConditionGrade(selected(), grade))}
                    >
                      <strong>{grade}</strong>
                      <span>{count().toLocaleString('en-US')}</span>
                    </button>
                  );
                }}
              </For>
            </div>

            <div class="cond-range-box">
              <div class="cond-range-head">
                <span>Range</span>
                <span class="cond-range-val">
                  {bounds().isAll
                    ? 'NM → Poor'
                    : (bounds().isContiguous
                      ? `${CONDITION_GRADES[bounds().fromIdx]} → ${CONDITION_GRADES[bounds().toIdx]}`
                      : selected().join(', '))}
                </span>
              </div>
              <div class={['cond-range-slider', { 'is-split': !bounds().isContiguous }]}>
                <div class="cond-range-track" aria-hidden="true">
                  <div class="cond-range-fill" style={rangeFillStyle()} />
                </div>
                <input
                  type="range"
                  class="cond-range-input is-min"
                  min="0"
                  max={CONDITION_GRADES.length - 1}
                  step="1"
                  aria-label="Best condition in range"
                  style={{ 'z-index': bounds().fromIdx >= CONDITION_GRADES.length - 1 ? 4 : 2 }}
                  prop:value={String(bounds().fromIdx)}
                  onInput={onRangeMinInput}
                />
                <input
                  type="range"
                  class="cond-range-input is-max"
                  min="0"
                  max={CONDITION_GRADES.length - 1}
                  step="1"
                  aria-label="Lowest condition in range"
                  prop:value={String(bounds().toIdx)}
                  onInput={onRangeMaxInput}
                />
              </div>
              <div class="cond-range-ticks" aria-hidden="true">
                <For each={CONDITION_GRADES}>
                  {(grade) => <span>{grade}</span>}
                </For>
              </div>
            </div>

            <div class="cond-filter-presets" role="group" aria-label="Condition range presets">
              <For each={PRESETS}>
                {(preset) => (
                  <button
                    type="button"
                    class={['cond-preset-btn', { on: presetMatches(preset) }]}
                    onClick={() => props.onChange?.(selectConditionRange(preset.range[0], preset.range[1]))}
                  >
                    {preset.label}
                  </button>
                )}
              </For>
            </div>
          </div>
        </Portal>
      </Show>
    </div>
  );
}
