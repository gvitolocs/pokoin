import { createEffect, createMemo, createSignal, For, Show } from 'solid-js';
import {
  locationBoxSuggestions,
  parseListingLocation,
  splitLocationClause,
} from '@market/inventory-listings.js';

function replaceActiveClause(raw, nextValue) {
  const { prefix, neg } = splitLocationClause(raw);
  if (!nextValue) return prefix.replace(/;\s*$/, '').trim();
  const mark = neg && nextValue !== '""' ? '!' : '';
  return `${prefix}${mark}${nextValue}`;
}

/**
 * Scan-Desk-consistent Location filter combobox for MyPokoin.
 * Replaces the native `<datalist>` (which dumped every individual card slot)
 * with a compact dark Pokoin popover listing Boxes + optional divider Stacks,
 * while preserving full free-text filter syntax (`;`, `!`, `""`, `BOX-28`).
 */
export default function LocationFilter(props) {
  const [open, setOpen] = createSignal(false);
  const [activeIndex, setActiveIndex] = createSignal(0);
  const [posJump, setPosJump] = createSignal('');
  let rootRef = null;
  let inputRef = null;

  createEffect(open, (isOpen) => {
    if (!isOpen) return undefined;
    const onPointerDown = (event) => {
      if (rootRef && !rootRef.contains(event.target)) setOpen(false);
    };
    document.addEventListener('mousedown', onPointerDown);
    return () => document.removeEventListener('mousedown', onPointerDown);
  });

  const boxes = () => (Array.isArray(props.boxes) ? props.boxes : []);
  const clause = createMemo(() => splitLocationClause(props.value || ''));

  const activeBoxEntry = createMemo(() => {
    const token = clause().token;
    if (!token || token === '""' || token === "''") return null;
    const parsed = parseListingLocation(token);
    const wanted = (parsed.box || token).trim().toLowerCase();
    if (!wanted) return null;
    const entry = boxes().find((b) => b.name.toLowerCase() === wanted);
    if (!entry) return null;
    return {
      entry,
      stack: parsed.stack,
    };
  });

  // When an exact box is already selected, keep all boxes visible so the seller
  // can switch between boxes in one click; while typing a partial name, narrow the list.
  const suggestions = createMemo(() => (
    activeBoxEntry() ? boxes().slice(0, 16) : locationBoxSuggestions(boxes(), props.value || '')
  ));

  const hasValue = () => String(props.value || '').trim().length > 0;
  const isEmptyFilter = () => clause().token === '""' || clause().token === "''";

  const pickBox = (entry) => {
    const current = activeBoxEntry();
    const sameBoxWhole = current && current.entry.name.toLowerCase() === entry.name.toLowerCase() && current.stack == null;
    if (sameBoxWhole) {
      setOpen(false);
      return;
    }
    props.onChange(replaceActiveClause(props.value || '', entry.name));
    setActiveIndex(0);
    setPosJump('');
    // Boxes with divider stacks or numbered positions stay open one step so
    // the seller can jump to a stack/position right away; flat boxes close immediately.
    if (!entry.stacks?.length && !entry.positions?.length) setOpen(false);
  };

  const pickStack = (boxName, stackNum) => {
    const next = stackNum == null ? boxName : `${boxName}·${stackNum}`;
    props.onChange(replaceActiveClause(props.value || '', next));
    setPosJump('');
    setOpen(false);
  };

  const submitPosJump = (boxName) => {
    const n = Number.parseInt(posJump().trim(), 10);
    if (!Number.isFinite(n) || n <= 0) return;
    pickStack(boxName, n);
  };

  const pickUnlocated = () => {
    props.onChange(replaceActiveClause(props.value || '', '""'));
    setOpen(false);
  };

  const clearFilter = () => {
    props.onChange('');
    setActiveIndex(0);
    inputRef?.focus();
  };

  const onKeyDown = (event) => {
    const list = suggestions();
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      if (!open()) {
        setOpen(true);
        setActiveIndex(0);
      } else if (list.length) {
        setActiveIndex((i) => Math.min(list.length - 1, i + 1));
      }
      return;
    }
    if (event.key === 'ArrowUp') {
      event.preventDefault();
      if (open() && list.length) {
        setActiveIndex((i) => Math.max(0, i - 1));
      }
      return;
    }
    if (event.key === 'Enter') {
      if (open() && list.length) {
        const picked = list[Math.min(activeIndex(), list.length - 1)];
        const current = activeBoxEntry();
        if (picked && (!current || current.entry.name.toLowerCase() !== picked.name.toLowerCase())) {
          event.preventDefault();
          pickBox(picked);
          return;
        }
      }
      setOpen(false);
      return;
    }
    if (event.key === 'Escape') {
      if (open()) {
        event.preventDefault();
        setOpen(false);
      }
    }
  };

  const showMenu = () => open() && (boxes().length > 0 || (props.unlocatedCount || 0) > 0);

  return (
    <div
      ref={(el) => { rootRef = el; }}
      class={['inv-loc-wrap', { 'is-open': showMenu(), 'has-value': hasValue() }]}
    >
      <span class="inv-loc-icon" aria-hidden="true">
        <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
          <path d="M21 8.5L12 4 3 8.5v7L12 20l9-4.5v-7z" fill="currentColor" fill-opacity="0.12" />
          <path d="M3 8.5L12 13l9-4.5" />
          <path d="M12 13v7" />
        </svg>
      </span>
      <input
        ref={(el) => { inputRef = el; }}
        class="inv-search inv-loc-filter"
        type="text"
        autocomplete="off"
        spellcheck={false}
        role="combobox"
        aria-expanded={String(showMenu())}
        aria-controls="inv-loc-menu"
        aria-autocomplete="list"
        aria-label="Filter by location"
        placeholder="Location (box, stack…)"
        title='Filter by box or stack. Use ; for OR, ! to exclude, or "" for no location.'
        value={props.value || ''}
        onFocus={() => {
          setOpen(true);
          setActiveIndex(0);
        }}
        onInput={(event) => {
          props.onChange(event.currentTarget.value);
          setOpen(true);
          setActiveIndex(0);
        }}
        onKeyDown={onKeyDown}
      />
      <Show when={hasValue()}>
        <button
          type="button"
          class="inv-loc-clear"
          aria-label="Clear location filter"
          title="Clear location filter"
          onMouseDown={(event) => event.preventDefault()}
          onClick={clearFilter}
        >
          <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round">
            <path d="M18 6L6 18M6 6l12 12" />
          </svg>
        </button>
      </Show>
      <button
        type="button"
        class="inv-loc-caret"
        aria-label={showMenu() ? 'Close locations menu' : 'Open locations menu'}
        aria-expanded={String(showMenu())}
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => {
          const next = !open();
          setOpen(next);
          if (next) {
            setActiveIndex(0);
            inputRef?.focus();
          }
        }}
      >
        <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round">
          <path d="M6 9l6 6 6-6" />
        </svg>
      </button>

      <Show when={showMenu()}>
        <div id="inv-loc-menu" class="inv-loc-menu" role="dialog" aria-label="Filter by location box">
          <Show
            when={suggestions().length > 0}
            fallback={<p class="inv-loc-empty">No matching boxes</p>}
          >
            <div class="inv-loc-sec-head">
              <span>Boxes</span>
              <span class="inv-loc-sec-meta">{boxes().length}</span>
            </div>
            <ul class="inv-loc-list" role="listbox" aria-label="Storage boxes">
              <For each={suggestions()}>
                {(entry, i) => {
                  const isSelected = () => activeBoxEntry()?.entry.name.toLowerCase() === entry.name.toLowerCase();
                  const isHighlighted = () => i() === activeIndex();
                  return (
                    <li role="presentation">
                      <button
                        type="button"
                        role="option"
                        aria-selected={String(isSelected())}
                        class={['inv-loc-opt', { on: isSelected(), active: isHighlighted() }]}
                        onMouseDown={(event) => event.preventDefault()}
                        onMouseEnter={() => setActiveIndex(i())}
                        onClick={() => pickBox(entry)}
                      >
                        <span class="inv-loc-opt-name">{entry.name}</span>
                        <span class="inv-loc-opt-meta">
                          <Show
                            when={entry.stacks?.length}
                            fallback={(
                              <Show when={entry.positionRange}>
                                {(range) => (
                                  <span class="inv-loc-opt-stacks">
                                    pos {range().min === range().max ? range().min : `${range().min}–${range().max}`}
                                  </span>
                                )}
                              </Show>
                            )}
                          >
                            <span class="inv-loc-opt-stacks">{entry.stacks.length} {entry.stacks.length === 1 ? 'stack' : 'stacks'}</span>
                          </Show>
                          <span class="inv-loc-opt-count">{entry.count.toLocaleString('en-US')}</span>
                        </span>
                      </button>
                    </li>
                  );
                }}
              </For>
            </ul>
          </Show>

          <Show when={activeBoxEntry()?.entry.stacks?.length}>
            {(stacksLen) => (
              <div class="inv-loc-stacks">
                <div class="inv-loc-sec-head">
                  <span>Stacks in {activeBoxEntry().entry.name}</span>
                  <span class="inv-loc-sec-meta">{stacksLen()}</span>
                </div>
                <div class="inv-loc-stack-chips" role="group" aria-label={`Stacks in ${activeBoxEntry().entry.name}`}>
                  <button
                    type="button"
                    class={['inv-loc-stack-chip', { on: activeBoxEntry().stack == null }]}
                    aria-pressed={String(activeBoxEntry().stack == null)}
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={() => pickStack(activeBoxEntry().entry.name, null)}
                  >
                    All
                  </button>
                  <For each={activeBoxEntry().entry.stacks}>
                    {(st) => (
                      <button
                        type="button"
                        class={['inv-loc-stack-chip', { on: activeBoxEntry().stack === st.stack }]}
                        aria-pressed={String(activeBoxEntry().stack === st.stack)}
                        title={`Stack ${st.stack} (${st.count} ${st.count === 1 ? 'listing' : 'listings'})`}
                        onMouseDown={(event) => event.preventDefault()}
                        onClick={() => pickStack(activeBoxEntry().entry.name, st.stack)}
                      >
                        {st.stack}
                      </button>
                    )}
                  </For>
                </div>
              </div>
            )}
          </Show>

          <Show when={!activeBoxEntry()?.entry.stacks?.length && activeBoxEntry()?.entry.positions?.length}>
            {(posLen) => {
              const entry = () => activeBoxEntry().entry;
              const range = () => entry().positionRange;
              return (
                <div class="inv-loc-stacks">
                  <div class="inv-loc-sec-head">
                    <span>Positions in {entry().name}</span>
                    <span class="inv-loc-sec-meta">
                      {range() && range().min !== range().max ? `${range().min}–${range().max} (${posLen()})` : posLen()}
                    </span>
                  </div>
                  <form
                    class="inv-loc-jump"
                    onSubmit={(event) => {
                      event.preventDefault();
                      submitPosJump(entry().name);
                    }}
                  >
                    <input
                      type="text"
                      inputmode="numeric"
                      pattern="[0-9]*"
                      class="inv-loc-jump-input"
                      placeholder={range() ? `Go to pos (${range().min}–${range().max})…` : 'Go to pos…'}
                      aria-label={`Jump to position in ${entry().name}`}
                      value={posJump()}
                      onInput={(event) => setPosJump(event.currentTarget.value.replace(/\D/g, '').slice(0, 5))}
                    />
                    <button
                      type="submit"
                      class="inv-loc-stack-chip"
                      disabled={!posJump().trim()}
                      onMouseDown={(event) => event.preventDefault()}
                    >
                      Go
                    </button>
                  </form>
                  <div class="inv-loc-stack-chips" role="group" aria-label={`Positions in ${entry().name}`}>
                    <button
                      type="button"
                      class={['inv-loc-stack-chip', { on: activeBoxEntry().stack == null }]}
                      aria-pressed={String(activeBoxEntry().stack == null)}
                      onMouseDown={(event) => event.preventDefault()}
                      onClick={() => pickStack(entry().name, null)}
                    >
                      All
                    </button>
                    <For each={entry().positions.slice(0, 24)}>
                      {(p) => (
                        <button
                          type="button"
                          class={['inv-loc-stack-chip', { on: activeBoxEntry().stack === p.position }]}
                          aria-pressed={String(activeBoxEntry().stack === p.position)}
                          title={`Position ${p.position} (${p.count} ${p.count === 1 ? 'listing' : 'listings'})`}
                          onMouseDown={(event) => event.preventDefault()}
                          onClick={() => pickStack(entry().name, p.position)}
                        >
                          {p.position}
                        </button>
                      )}
                    </For>
                  </div>
                </div>
              );
            }}
          </Show>

          <div class="inv-loc-foot">
            <Show
              when={(props.unlocatedCount || 0) > 0}
              fallback={<span class="inv-loc-hint">Use <code>;</code> OR · <code>!</code> exclude</span>}
            >
              <button
                type="button"
                class={['inv-loc-chip-btn', { on: isEmptyFilter() }]}
                onMouseDown={(event) => event.preventDefault()}
                onClick={pickUnlocated}
              >
                <span>No location</span>
                <b>{(props.unlocatedCount || 0).toLocaleString('en-US')}</b>
              </button>
            </Show>
            <Show
              when={hasValue()}
              fallback={
                <Show when={(props.unlocatedCount || 0) > 0}>
                  <span class="inv-loc-hint"><code>;</code> OR · <code>!</code> not</span>
                </Show>
              }
            >
              <button
                type="button"
                class="inv-loc-reset"
                onMouseDown={(event) => event.preventDefault()}
                onClick={clearFilter}
              >
                Clear
              </button>
            </Show>
          </div>
        </div>
      </Show>
    </div>
  );
}
