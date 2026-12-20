import { createEffect, createSignal, For, Show } from 'solid-js';
import { Portal } from '@solidjs/web';
import { conditionChipSrc, conditionLabel, rarityIconSrc } from '@market/listing-meta.js';
import { flagSrc } from '@market/locale.js';
import { formatSellerPrice } from '@market/seller-currency.js';
import { CONDITIONS, FINISHES, LANGUAGES, STACK_SIZES, scanFinishOptions } from '@market/scan-model.js';
import { strategyColorHex, withStrategyVisual } from '@market/pricer.js';
import { GroupIcon, SparkleIcon, StrategyIcon } from '../../components/pricer/icons.jsx';
import { focusSelectedOption, handleListboxKeyDown } from '../../lib/a11y.js';

const LANGUAGE_NAME = Object.freeze({
  EN: 'English',
  IT: 'Italian',
  FR: 'French',
  DE: 'German',
  ES: 'Spanish',
  JP: 'Japanese',
  PT: 'Portuguese',
  NL: 'Dutch',
  PL: 'Polish',
  RU: 'Russian',
  KO: 'Korean',
  ZH: 'Chinese (S)',
  ZHT: 'Chinese (T)',
  ID: 'Indonesian',
  TH: 'Thai',
  VI: 'Vietnamese',
});

export function placeMenu(anchor, minWidth = 160, estHeight = 260) {
  if (!anchor || typeof window === 'undefined') return { left: 8, top: 8, minWidth, maxHeight: 300 };
  const rect = anchor.getBoundingClientRect();
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const pad = 8;
  const width = Math.min(vw - pad * 2, Math.max(minWidth, Math.round(rect.width)));
  let left = Math.round(rect.left);
  if (left + width > vw - pad) left = Math.max(pad, Math.round(rect.right - width));
  if (left < pad) left = pad;

  const belowRoom = vh - rect.bottom - pad;
  const aboveRoom = rect.top - pad;
  let top;
  let maxHeight;
  if (belowRoom >= Math.min(estHeight, 180) || belowRoom >= aboveRoom) {
    top = Math.round(rect.bottom + 5);
    maxHeight = Math.max(120, Math.min(340, Math.floor(belowRoom - 6)));
  } else {
    maxHeight = Math.max(120, Math.min(340, Math.floor(aboveRoom - 6)));
    top = Math.max(pad, Math.round(rect.top - 5 - Math.min(estHeight, maxHeight)));
  }
  return { left, top, minWidth: width, maxHeight };
}

/**
 * Portal-backed dropdown menu with SVG icons (flags, condition chips, rarity
 * icons). Native `<select>` menus cannot render images inside `<option>`, so
 * ScanDesk uses this menu everywhere an attribute has a visual icon.
 */
export function ScanIconMenu(props) {
  const [open, setOpen] = createSignal(false);
  const [pos, setPos] = createSignal(null);
  let trigger = null;
  let menu = null;

  const openMenu = () => {
    if (props.disabled) return;
    setPos(placeMenu(trigger, props.minMenuWidth || 168, props.estHeight || 260));
    setOpen(true);
  };
  const closeMenu = () => setOpen(false);
  const toggleMenu = (event) => {
    event.stopPropagation();
    if (props.disabled) return;
    if (open()) closeMenu();
    else openMenu();
  };

  createEffect(open, (isOpen) => {
    if (!isOpen) return undefined;
    const raf = requestAnimationFrame(() => focusSelectedOption(menu));
    const onDocDown = (event) => {
      if (trigger?.contains(event.target) || menu?.contains(event.target)) return;
      closeMenu();
    };
    const onKey = (event) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        closeMenu();
        trigger?.focus();
      }
    };
    const onScroll = (event) => {
      if (menu && (event.target === menu || menu.contains(event.target))) return;
      closeMenu();
    };
    const onResize = () => closeMenu();
    document.addEventListener('mousedown', onDocDown, true);
    document.addEventListener('keydown', onKey, true);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', onResize);
    window.addEventListener('pokoin-fold-change', onResize);
    return () => {
      cancelAnimationFrame(raf);
      document.removeEventListener('mousedown', onDocDown, true);
      document.removeEventListener('keydown', onKey, true);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', onResize);
      window.removeEventListener('pokoin-fold-change', onResize);
    };
  });

  const pick = (value) => {
    closeMenu();
    trigger?.focus();
    if (value !== props.value) props.onChange?.(value);
  };

  return (
    <>
      <button
        ref={(el) => { trigger = el; }}
        type="button"
        class={['scan-menu-trigger', props.triggerClass, { 'is-open': open() }]}
        disabled={props.disabled}
        tabindex={props.tabIndex}
        aria-haspopup="listbox"
        aria-expanded={String(open())}
        aria-label={props.ariaLabel}
        title={props.title}
        onClick={toggleMenu}
      >
        {props.triggerContent}
        <Show when={!props.hideCaret}>
          <span class="scan-menu-caret" aria-hidden="true">▾</span>
        </Show>
      </button>
      <Show when={open() && pos()}>
        {(box) => (
          <Portal mount={document.body}>
            <div
              ref={(el) => { menu = el; }}
              class={['scan-menu-pop', props.menuClass]}
              role="listbox"
              aria-label={props.ariaLabel}
              style={{
                left: `${box().left}px`,
                top: `${box().top}px`,
                'min-width': `${box().minWidth}px`,
                'max-height': `${box().maxHeight}px`,
              }}
              onMouseDown={(event) => event.stopPropagation()}
              onKeyDown={(event) => handleListboxKeyDown(event, menu, { onClose: closeMenu, triggerEl: trigger })}
            >
              <Show when={props.keepLabel}>
                <button
                  type="button"
                  role="option"
                  aria-selected={String(props.value === '')}
                  class={['scan-menu-opt', 'is-keep', { on: props.value === '' }]}
                  onClick={() => pick('')}
                >
                  <span class="scan-menu-opt-label">{props.keepLabel}</span>
                  <Show when={props.value === ''}>
                    <span class="scan-menu-check" aria-hidden="true">✓</span>
                  </Show>
                </button>
              </Show>
              <For each={props.options}>
                {(option) => {
                  const selected = () => option.value === props.value;
                  return (
                    <button
                      type="button"
                      role="option"
                      aria-selected={String(selected())}
                      class={['scan-menu-opt', { on: selected() }]}
                      onClick={() => pick(option.value)}
                    >
                      <Show when={option.icon}>
                        <img
                          class={option.iconClass || 'scan-menu-opt-icon'}
                          src={option.icon}
                          alt=""
                          width={option.iconWidth || 18}
                          height={option.iconHeight || 18}
                        />
                      </Show>
                      <span class="scan-menu-opt-label">{option.label}</span>
                      <Show when={option.sub}>
                        <em class="scan-menu-opt-sub">{option.sub}</em>
                      </Show>
                      <Show when={selected()}>
                        <span class="scan-menu-check" aria-hidden="true">✓</span>
                      </Show>
                    </button>
                  );
                }}
              </For>
            </div>
          </Portal>
        )}
      </Show>
    </>
  );
}

/** Language selector showing circular country flag SVGs on both trigger and options. */
export function ScanFlagPicker(props) {
  const value = () => String(props.value ?? '');
  const codes = () => {
    const v = value();
    if (!v || LANGUAGES.includes(v)) return LANGUAGES;
    return [v, ...LANGUAGES];
  };
  const options = () => codes().map((code) => ({
    value: code,
    label: code,
    sub: LANGUAGE_NAME[code] || '',
    icon: flagSrc(code),
    iconClass: 'scan-lang-flag',
    iconWidth: 18,
    iconHeight: 18,
  }));
  const displayCode = () => value() || (props.keepLabel ? '' : 'EN');
  return (
    <ScanIconMenu
      value={value()}
      options={options()}
      keepLabel={props.keepLabel}
      disabled={props.disabled}
      tabIndex={props.tabIndex}
      hideCaret={props.compact}
      minMenuWidth={184}
      estHeight={320}
      ariaLabel={props.ariaLabel || `Language ${displayCode() || props.keepLabel || 'EN'}`}
      title={props.title || (displayCode() ? `${displayCode()} · ${LANGUAGE_NAME[displayCode()] || ''}`.trim() : props.keepLabel)}
      triggerClass={[props.compact ? 'is-compact-icon' : 'is-labeled', props.triggerClass]}
      onChange={props.onChange}
      triggerContent={(
        <Show when={displayCode()} fallback={<span class="scan-menu-val is-keep">{props.keepLabel}</span>}>
          {(code) => (
            <>
              <img class="scan-lang-flag" src={flagSrc(code())} alt="" width="18" height="18" />
              <Show when={!props.compact}>
                <span class="scan-menu-val">{code()}</span>
              </Show>
            </>
          )}
        </Show>
      )}
    />
  );
}

/** Condition selector showing colored grade chip SVGs on both trigger and options. */
export function ScanConditionPicker(props) {
  const value = () => String(props.value ?? '');
  const options = () => CONDITIONS.map((code) => ({
    value: code,
    label: code,
    sub: conditionLabel(code),
    icon: conditionChipSrc(code),
    iconClass: 'scan-cond-chip',
    iconWidth: 26,
    iconHeight: 18,
  }));
  return (
    <ScanIconMenu
      value={value()}
      options={options()}
      keepLabel={props.keepLabel}
      disabled={props.disabled}
      tabIndex={props.tabIndex}
      hideCaret={props.compact}
      minMenuWidth={196}
      estHeight={230}
      ariaLabel={props.ariaLabel || `Condition ${value() || props.keepLabel || 'NM'}`}
      title={props.title || (value() ? `${value()} · ${conditionLabel(value())}` : props.keepLabel)}
      triggerClass={[props.compact ? 'is-compact-icon' : 'is-labeled', props.triggerClass]}
      onChange={props.onChange}
      triggerContent={(
        <Show when={value()} fallback={<span class="scan-menu-val is-keep">{props.keepLabel}</span>}>
          {(code) => (
            <>
              <img class="scan-cond-chip" src={conditionChipSrc(code())} alt="" width="28" height="20" />
              <Show when={!props.compact}>
                <span class="scan-menu-val">{code()}</span>
              </Show>
            </>
          )}
        </Show>
      )}
    />
  );
}

/** Rarity / finish selector showing bespoke SVG icons on both trigger and options. */
export function ScanRarityPicker(props) {
  const value = () => String(props.value ?? '');
  const finishes = () => props.finishes || scanFinishOptions(props.game);
  const options = () => finishes().map((entry) => ({
    value: entry.value,
    label: entry.label,
    icon: rarityIconSrc(entry.value === 'foil' ? 'holo' : entry.value),
    iconClass: 'scan-rarity-icon',
    iconWidth: 18,
    iconHeight: 18,
  }));
  const current = () => finishes().find((entry) => entry.value === value()) || null;
  return (
    <ScanIconMenu
      value={value()}
      options={options()}
      keepLabel={props.keepLabel}
      disabled={props.disabled}
      tabIndex={props.tabIndex}
      minMenuWidth={168}
      estHeight={248}
      ariaLabel={props.ariaLabel || `Rarity ${current()?.label || props.keepLabel || 'Standard'}`}
      title={props.title || current()?.label || props.keepLabel || 'Rarity'}
      triggerClass={['is-labeled', 'is-rarity', props.triggerClass]}
      onChange={props.onChange}
      triggerContent={(
        <Show when={current()} fallback={<span class="scan-menu-val is-keep">{props.keepLabel}</span>}>
          {(item) => (
            <>
              <img class="scan-rarity-icon" src={rarityIconSrc(item().value)} alt="" width="17" height="17" />
              <span class="scan-menu-val">{item().label}</span>
            </>
          )}
        </Show>
      )}
    />
  );
}


const SLOT_STACK_CHIPS = [1, 10, 25, 50, 80, 100].filter((n) => STACK_SIZES.includes(n));

function clampSlotInt(raw, max = 9999) {
  const n = Math.trunc(Number(String(raw ?? '').replace(/[^0-9]/g, '')));
  if (!Number.isFinite(n) || n < 1) return 1;
  return Math.min(max, n);
}

/**
 * Interactive position pill (`·41·43` / `·1`) on every Scan Desk table row and
 * grid tile. Opens a Portal popover so the seller can adjust that card's stack
 * size, stack number, and starting position directly without clipping inside
 * `.scan-tile` container queries.
 */
export function slotDisplayParts(slot) {
  if (!slot) return null;
  const size = slot.stackSize || 1;
  if (size === 1) {
    const a = slot.stack || slot.start;
    const b = slot.endStack || slot.stack || slot.end;
    return { stack: b > a ? `${a}-${b}` : String(a), pos: '', endStack: '', endPos: '' };
  }
  const stack = slot.stack || 1;
  if ((slot.endStack || stack) !== stack) {
    return {
      stack: String(stack),
      pos: String(slot.start),
      endStack: String(slot.endStack),
      endPos: String(slot.end),
    };
  }
  return {
    stack: String(stack),
    pos: slot.end > slot.start ? `${slot.start}-${slot.end}` : String(slot.start),
    endStack: '',
    endPos: '',
  };
}

export function SlotBadge(props) {
  const parts = () => slotDisplayParts(props.slot);
  return (
    <Show when={parts()} fallback={props.fallback || null}>
      {(p) => (
        <span class="loc-slot-parts">
          <span class="loc-slot-stack" title="Stack">{p().stack}</span>
          <Show when={p().pos}>
            <span class="loc-slot-pos" title="Position in stack">{p().pos}</span>
          </Show>
          <Show when={p().endStack}>
            <span class="loc-slot-sep">–</span>
            <span class="loc-slot-stack" title="End stack">{p().endStack}</span>
            <span class="loc-slot-pos" title="End position">{p().endPos}</span>
          </Show>
        </span>
      )}
    </Show>
  );
}

export function ScanSlotPicker(props) {
  const [open, setOpen] = createSignal(false);
  const [pos, setPos] = createSignal(null);
  const [sizeDraft, setSizeDraft] = createSignal('1');
  const [stackDraft, setStackDraft] = createSignal('1');
  const [posDraft, setPosDraft] = createSignal('1');
  const [sizeMenuOpen, setSizeMenuOpen] = createSignal(false);
  let trigger = null;
  let menu = null;

  const seedFromProps = () => {
    const slot = props.slot;
    const snap = props.row?.defaultsSnapshot || {};
    const sz = clampSlotInt(slot?.stackSize ?? snap.stackSize ?? 1, 9999);
    const st = clampSlotInt(slot?.stack ?? snap.stack ?? 1, 9999);
    const sp = sz === 1 ? 1 : clampSlotInt(slot?.start ?? snap.startPosition ?? 1, sz);
    setSizeDraft(String(sz));
    setStackDraft(String(st));
    setPosDraft(String(sp));
  };

  const openMenu = () => {
    if (props.disabled) return;
    seedFromProps();
    setSizeMenuOpen(false);
    setPos(placeMenu(trigger, 324, 224));
    setOpen(true);
  };
  const closeMenu = () => {
    setSizeMenuOpen(false);
    setOpen(false);
  };
  const toggleMenu = (event) => {
    event.stopPropagation();
    if (props.disabled) return;
    if (open()) closeMenu();
    else openMenu();
  };

  createEffect(open, (isOpen) => {
    if (!isOpen) return undefined;
    const onDocDown = (event) => {
      if (trigger?.contains(event.target) || menu?.contains(event.target)) return;
      closeMenu();
    };
    const onKey = (event) => {
      if (event.key === 'Escape') {
        event.stopPropagation();
        closeMenu();
        trigger?.focus();
      }
    };
    const onScroll = (event) => {
      if (menu && (event.target === menu || menu.contains(event.target))) return;
      closeMenu();
    };
    const onResize = () => closeMenu();
    document.addEventListener('mousedown', onDocDown, true);
    document.addEventListener('keydown', onKey, true);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', onResize);
    return () => {
      document.removeEventListener('mousedown', onDocDown, true);
      document.removeEventListener('keydown', onKey, true);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', onResize);
    };
  });

  const parsedSize = () => clampSlotInt(sizeDraft(), 9999);
  const parsedStack = () => clampSlotInt(stackDraft(), 9999);
  const parsedPos = () => (parsedSize() === 1 ? 1 : clampSlotInt(posDraft(), parsedSize()));

  const boxName = () => String(props.row?.location || '').trim();
  const previewLabel = () => {
    const box = boxName();
    const sz = parsedSize();
    const st = parsedStack();
    const sp = parsedPos();
    const suffix = sz > 1 ? ` Stack ${st} · Pos ${sp}` : ` Stack ${st}`;
    return box ? `${box}${suffix}` : suffix.trim();
  };

  const chooseSize = (n) => {
    const sz = clampSlotInt(n, 9999);
    setSizeDraft(String(sz));
    setSizeMenuOpen(false);
    if (sz === 1) setPosDraft('1');
    else setPosDraft(String(Math.min(sz, clampSlotInt(posDraft(), 9999))));
  };

  const clearLocation = () => {
    closeMenu();
    props.onApply?.({ location: '' });
  };

  const commit = (event) => {
    event?.preventDefault?.();
    const stackSize = parsedSize();
    const stack = parsedStack();
    const startPosition = parsedPos();
    closeMenu();
    props.onApply?.({ stackSize, stack, startPosition });
  };

  const onInputKey = (event) => {
    if (event.key === 'Enter') {
      event.preventDefault();
      commit();
    }
  };

  return (
    <>
      <button
        ref={(el) => { trigger = el; }}
        type="button"
        class={['loc-slot', 'loc-slot-btn', { 'is-open': open() }]}
        tabindex={-1}
        disabled={props.disabled}
        aria-haspopup="dialog"
        aria-expanded={String(open())}
        aria-label={`Edit position ${props.label || ''}`.trim()}
        title={props.title || 'Click to edit stack & position'}
        onClick={toggleMenu}
      >
        <SlotBadge slot={props.slot} fallback={props.label} />
      </button>
      <Show when={open() && pos()}>
        {(box) => (
          <Portal>
            <form
              ref={(el) => { menu = el; }}
              class="scan-menu-pop scan-slot-pop"
              role="dialog"
              aria-label="Card position"
              style={{
                left: `${box().left}px`,
                top: `${box().top}px`,
                width: `${Math.max(324, box().minWidth)}px`,
                'max-height': `${box().maxHeight}px`,
              }}
              onMouseDown={(event) => event.stopPropagation()}
              onSubmit={commit}
            >
              <div class="scan-slot-pop-head">
                <strong>Position</strong>
                <span class="scan-slot-pop-preview" title={previewLabel()}>
                  <Show when={boxName()}><span class="scan-slot-pop-box">{boxName()}</span></Show>
                  <span class="loc-slot-stack">{parsedStack()}</span>
                  <Show when={parsedSize() > 1}>
                    <span class="loc-slot-pos">{parsedPos()}</span>
                  </Show>
                </span>
              </div>
              <div class="scan-bulk-stack-nums">
                <label class="is-size">
                  <span>Size</span>
                  <div class="scan-slot-size-wrap">
                    <input
                      inputmode="numeric"
                      value={sizeDraft()}
                      aria-label="Cards per stack"
                      aria-expanded={String(sizeMenuOpen())}
                      onFocus={() => setSizeMenuOpen(true)}
                      onClick={() => setSizeMenuOpen(true)}
                      onBlur={() => setTimeout(() => setSizeMenuOpen(false), 120)}
                      onInput={(e) => {
                        setSizeDraft(e.currentTarget.value.replace(/[^0-9]/g, ''));
                        setSizeMenuOpen(true);
                      }}
                      onKeyDown={(e) => {
                        if (e.key === 'Escape' && sizeMenuOpen()) {
                          e.stopPropagation();
                          setSizeMenuOpen(false);
                          return;
                        }
                        onInputKey(e);
                      }}
                    />
                    <Show when={sizeMenuOpen()}>
                      <div class="scan-slot-size-menu" role="listbox" aria-label="Suggested stack sizes">
                        <For each={SLOT_STACK_CHIPS}>
                          {(n) => (
                            <button
                              type="button"
                              role="option"
                              aria-selected={String(parsedSize() === n)}
                              class={['scan-slot-size-opt', { on: parsedSize() === n }]}
                              onMouseDown={(e) => {
                                e.preventDefault();
                                chooseSize(n);
                              }}
                            >
                              {n}
                            </button>
                          )}
                        </For>
                      </div>
                    </Show>
                  </div>
                </label>
                <label class="is-stack">
                  <span>#Stack</span>
                  <input
                    inputmode="numeric"
                    value={stackDraft()}
                    aria-label="Stack number"
                    onFocus={() => setSizeMenuOpen(false)}
                    onInput={(e) => setStackDraft(e.currentTarget.value.replace(/[^0-9]/g, ''))}
                    onKeyDown={onInputKey}
                  />
                </label>
                <Show when={parsedSize() > 1}>
                  <label class="is-pos">
                    <span>#Position</span>
                    <input
                      inputmode="numeric"
                      value={posDraft()}
                      aria-label="Position in stack"
                      onFocus={() => setSizeMenuOpen(false)}
                      onInput={(e) => setPosDraft(e.currentTarget.value.replace(/[^0-9]/g, ''))}
                      onKeyDown={onInputKey}
                    />
                  </label>
                </Show>
              </div>
              <div class="scan-slot-pop-actions">
                <button type="button" class="btn ghost scan-slot-pop-clear" onClick={clearLocation}>No location</button>
                <span class="scan-slot-pop-right">
                  <button type="button" class="btn ghost" onClick={closeMenu}>Cancel</button>
                  <button type="submit" class="btn scan-slot-pop-apply">Apply</button>
                </span>
              </div>
            </form>
          </Portal>
        )}
      </Show>
    </>
  );
}

/**
 * Custom Pricing dropdown for Batch Defaults:
 * - "Suggested prices" in gold with an SVG sparkle icon (no verbose brackets)
 * - Groups and strategies in a dark portal listbox with their SVG icons & colors.
 */
export function PricingPicker(props) {
  const [open, setOpen] = createSignal(false);
  const [pos, setPos] = createSignal(null);
  let trigger = null;
  let menu = null;

  const groups = () => props.groups || [];
  const strategies = () => props.strategies || [];
  const rawStrategies = () => Array.isArray(props.pricing?.strategies) ? props.pricing.strategies : [];
  const rawGroups = () => Array.isArray(props.pricing?.groups) ? props.pricing.groups : [];

  const strategyMetaById = (id) => {
    const found = rawStrategies().find((s) => String(s.id) === String(id));
    if (!found) return null;
    const vis = withStrategyVisual(found);
    return {
      icon: vis.icon,
      action: found.action,
      color: strategyColorHex(vis.color, found.action),
    };
  };

  const optionVisual = (value) => {
    const text = String(value || '');
    if (text.startsWith('strategy:')) {
      const id = text.slice(9);
      return { kind: 'strategy', meta: strategyMetaById(id) };
    }
    if (text.startsWith('group:')) {
      const id = text.slice(6);
      const grp = rawGroups().find((g) => String(g.id) === String(id));
      const meta = grp ? strategyMetaById(grp.strategyId) : null;
      return { kind: 'group', meta };
    }
    return { kind: 'suggested', meta: null };
  };

  const currentLabel = () => {
    const val = String(props.value || '');
    if (!val) return 'Suggested prices';
    const g = groups().find((o) => o.value === val);
    if (g) return g.label;
    const s = strategies().find((o) => o.value === val);
    if (s) return s.label;
    return 'Suggested prices';
  };

  const currentVisual = () => optionVisual(props.value);
  const isSuggested = () => !String(props.value || '');

  const openMenu = () => {
    if (props.disabled) return;
    setPos(placeMenu(trigger, 232, 280));
    setOpen(true);
  };
  const closeMenu = () => setOpen(false);
  const toggleMenu = (event) => {
    event.stopPropagation();
    if (props.disabled) return;
    if (open()) closeMenu();
    else openMenu();
  };

  createEffect(open, (isOpen) => {
    if (!isOpen) return undefined;
    const onDocDown = (event) => {
      if (trigger?.contains(event.target) || menu?.contains(event.target)) return;
      closeMenu();
    };
    const onKey = (event) => {
      if (event.key === 'Escape') {
        event.stopPropagation();
        closeMenu();
        trigger?.focus();
      }
    };
    const onScroll = (event) => {
      if (menu && (event.target === menu || menu.contains(event.target))) return;
      closeMenu();
    };
    const onResize = () => closeMenu();
    document.addEventListener('mousedown', onDocDown, true);
    document.addEventListener('keydown', onKey, true);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', onResize);
    return () => {
      document.removeEventListener('mousedown', onDocDown, true);
      document.removeEventListener('keydown', onKey, true);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', onResize);
    };
  });

  const pick = (value) => {
    closeMenu();
    if (value !== String(props.value || '')) props.onChange?.(value);
  };

  const renderGlyph = (vis) => {
    if (vis.kind === 'suggested') {
      return (
        <span class="scan-pricing-glyph is-suggested" aria-hidden="true">
          <SparkleIcon size={15} />
        </span>
      );
    }
    if (vis.kind === 'group') {
      return (
        <span
          class="scan-pricing-glyph is-group"
          style={vis.meta?.color ? { color: vis.meta.color } : undefined}
          aria-hidden="true"
        >
          <GroupIcon size={15} />
        </span>
      );
    }
    return (
      <span
        class="scan-pricing-glyph is-strategy"
        style={vis.meta?.color ? { color: vis.meta.color } : undefined}
        aria-hidden="true"
      >
        <StrategyIcon icon={vis.meta?.icon} action={vis.meta?.action} size={15} />
      </span>
    );
  };

  return (
    <>
      <button
        ref={(el) => { trigger = el; }}
        type="button"
        class={['scan-menu-trigger', 'sd-picker-btn', 'sd-pricing-btn', { 'is-suggested': isSuggested(), 'is-open': open() }]}
        disabled={props.disabled}
        data-testid={props.testId || 'scan-pricing'}
        aria-haspopup="listbox"
        aria-expanded={String(open())}
        aria-label={props.ariaLabel || 'Pricing'}
        title={isSuggested() ? 'Suggested prices — active market, then Pokoin trend' : currentLabel()}
        onClick={toggleMenu}
      >
        {renderGlyph(currentVisual())}
        <span class={['scan-menu-val', { 'is-suggested': isSuggested() }]}>{currentLabel()}</span>
        <span class="scan-menu-caret" aria-hidden="true">▾</span>
      </button>
      <Show when={open() && pos()}>
        {(box) => (
          <Portal mount={document.body}>
            <div
              ref={(el) => { menu = el; }}
              class="scan-menu-pop scan-pricing-pop"
              role="listbox"
              aria-label={props.ariaLabel || 'Pricing'}
              style={{
                left: `${box().left}px`,
                top: `${box().top}px`,
                'min-width': `${box().minWidth}px`,
                'max-height': `${box().maxHeight}px`,
              }}
              onMouseDown={(event) => event.stopPropagation()}
            >
              <button
                type="button"
                role="option"
                aria-selected={String(isSuggested())}
                class={['scan-menu-opt', 'is-suggested', { on: isSuggested() }]}
                title="Active market, then Pokoin trend"
                onClick={() => pick('')}
              >
                <span class="scan-pricing-glyph is-suggested" aria-hidden="true">
                  <SparkleIcon size={15} />
                </span>
                <span class="scan-menu-opt-label">Suggested prices</span>
                <Show when={isSuggested()}>
                  <span class="scan-menu-check" aria-hidden="true">✓</span>
                </Show>
              </button>

              <Show when={groups().length || props.onAddGroup}>
                <div class="scan-menu-group-head" role="presentation">
                  <span class="scan-menu-group-label">Group</span>
                  <Show when={props.onAddGroup}>
                    <button
                      type="button"
                      class="scan-menu-group-add"
                      aria-label="Add pricing group"
                      title="Add pricing group"
                      onClick={(event) => {
                        event.stopPropagation();
                        closeMenu();
                        props.onAddGroup();
                      }}
                    >
                      +
                    </button>
                  </Show>
                </div>
                <For each={groups()}>
                  {(o) => {
                    const selected = () => o.value === String(props.value || '');
                    const vis = () => optionVisual(o.value);
                    const groupId = () => o.value.replace(/^group:/, '');
                    return (
                      <div class="scan-menu-opt-row">
                        <button
                          type="button"
                          role="option"
                          aria-selected={String(selected())}
                          class={['scan-menu-opt', { on: selected() }]}
                          onClick={() => pick(o.value)}
                        >
                          {renderGlyph(vis())}
                          <span class="scan-menu-opt-label">{o.label}</span>
                          <Show when={selected()}>
                            <span class="scan-menu-check" aria-hidden="true">✓</span>
                          </Show>
                        </button>
                        <Show when={props.onEditGroup}>
                          <button
                            type="button"
                            class="scan-menu-opt-edit"
                            aria-label={`Edit ${o.label}`}
                            title="Edit group"
                            onClick={(event) => {
                              event.stopPropagation();
                              closeMenu();
                              props.onEditGroup(groupId());
                            }}
                          >
                            <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                              <path d="M12 20h9" />
                              <path d="M16.5 3.5a2.12 2.12 0 1 1 3 3L7 19l-4 1 1-4Z" />
                            </svg>
                          </button>
                        </Show>
                      </div>
                    );
                  }}
                </For>
              </Show>

              <Show when={strategies().length || props.onAddStrategy}>
                <div class="scan-menu-group-head" role="presentation">
                  <span class="scan-menu-group-label">Price</span>
                  <Show when={props.onAddStrategy}>
                    <button
                      type="button"
                      class="scan-menu-group-add"
                      aria-label="Add pricing strategy"
                      title="Add pricing strategy"
                      onClick={(event) => {
                        event.stopPropagation();
                        closeMenu();
                        props.onAddStrategy();
                      }}
                    >
                      +
                    </button>
                  </Show>
                </div>
                <For each={strategies()}>
                  {(o) => {
                    const selected = () => o.value === String(props.value || '');
                    const vis = () => optionVisual(o.value);
                    const strategyId = () => o.value.replace(/^strategy:/, '');
                    return (
                      <div class="scan-menu-opt-row">
                        <button
                          type="button"
                          role="option"
                          aria-selected={String(selected())}
                          class={['scan-menu-opt', { on: selected() }]}
                          onClick={() => pick(o.value)}
                        >
                          {renderGlyph(vis())}
                          <span class="scan-menu-opt-label">{o.label}</span>
                          <Show when={selected()}>
                            <span class="scan-menu-check" aria-hidden="true">✓</span>
                          </Show>
                        </button>
                        <Show when={props.onEditStrategy}>
                          <button
                            type="button"
                            class="scan-menu-opt-edit"
                            aria-label={`Edit ${o.label}`}
                            title="Edit strategy"
                            onClick={(event) => {
                              event.stopPropagation();
                              closeMenu();
                              props.onEditStrategy(strategyId());
                            }}
                          >
                            <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                              <path d="M12 20h9" />
                              <path d="M16.5 3.5a2.12 2.12 0 1 1 3 3L7 19l-4 1 1-4Z" />
                            </svg>
                          </button>
                        </Show>
                      </div>
                    );
                  }}
                </For>
              </Show>
            </div>
          </Portal>
        )}
      </Show>
    </>
  );
}


/**
 * Exclamation-mark badge + Portal popover shown when a Cardmarket Pro strategy
 * finds no pro seller offers for a row, proposing CardTrader Pro and Cardmarket
 * Private fallback prices with one click.
 */
export function PriceFallbackAlert(props) {
  const [open, setOpen] = createSignal(false);
  const [pos, setPos] = createSignal(null);
  let trigger = null;
  let menu = null;

  const closeMenu = () => setOpen(false);
  const toggleMenu = (event) => {
    event.stopPropagation();
    if (props.disabled) return;
    if (open()) {
      closeMenu();
    } else {
      setPos(placeMenu(trigger, 304, 210));
      setOpen(true);
    }
  };

  createEffect(open, (isOpen) => {
    if (!isOpen) return undefined;
    const onDocDown = (event) => {
      if (trigger?.contains(event.target) || menu?.contains(event.target)) return;
      closeMenu();
    };
    const onKey = (event) => {
      if (event.key === 'Escape') {
        event.stopPropagation();
        closeMenu();
        trigger?.focus();
      }
    };
    const onScroll = (event) => {
      if (menu && (event.target === menu || menu.contains(event.target))) return;
      closeMenu();
    };
    const onResize = () => closeMenu();
    document.addEventListener('mousedown', onDocDown, true);
    document.addEventListener('keydown', onKey, true);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', onResize);
    return () => {
      document.removeEventListener('mousedown', onDocDown, true);
      document.removeEventListener('keydown', onKey, true);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', onResize);
    };
  });

  const fb = () => props.fallback;
  const priceLabel = (opt) => (
    opt.available && opt.pricePkn > 0
      ? formatSellerPrice(opt.pricePkn, props.priceCurrency || 'EUR')
      : 'No offer'
  );

  return (
    <Show when={fb()}>
      <button
        ref={(el) => { trigger = el; }}
        type="button"
        class={['c-price-warn-btn', { 'is-open': open() }]}
        disabled={props.disabled}
        aria-haspopup="dialog"
        aria-expanded={String(open())}
        aria-label="No Cardmarket Pro seller data — click for fallback options"
        title="No Cardmarket Pro seller data — click to use CardTrader Pro or Cardmarket Private"
        onClick={toggleMenu}
      >
        !
      </button>
      <Show when={open() && pos()}>
        {(box) => (
          <Portal mount={document.body}>
            <div
              ref={(el) => { menu = el; }}
              class="scan-menu-pop scan-price-fallback-pop"
              role="dialog"
              aria-label="No Cardmarket Pro seller data"
              style={{
                left: `${box().left}px`,
                top: `${box().top}px`,
                width: `${Math.max(304, box().minWidth)}px`,
                'max-height': `${box().maxHeight}px`,
              }}
              onMouseDown={(event) => event.stopPropagation()}
            >
              <div class="scan-pf-head">
                <span class="scan-pf-badge" aria-hidden="true">!</span>
                <strong>No pro seller data</strong>
              </div>
              <p class="scan-pf-copy">
                {fb().message} Choose a fallback price for this card:
              </p>
              <div class="scan-pf-options">
                <For each={fb().options}>
                  {(opt) => (
                    <button
                      type="button"
                      class={['scan-pf-opt', { 'is-disabled': !opt.available }]}
                      disabled={!opt.available}
                      onClick={() => {
                        if (!opt.available || !(opt.pricePkn > 0)) return;
                        closeMenu();
                        props.onPickFallback?.(opt.pricePkn, opt.id);
                      }}
                    >
                      <span class="scan-pf-opt-text">
                        <strong>{opt.title}</strong>
                        <small>{opt.subtitle}</small>
                      </span>
                      <span class={['scan-pf-opt-price', { 'is-empty': !opt.available }]}>
                        {priceLabel(opt)}
                      </span>
                    </button>
                  )}
                </For>
              </div>
            </div>
          </Portal>
        )}
      </Show>
    </Show>
  );
}
