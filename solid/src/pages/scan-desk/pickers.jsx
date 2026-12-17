import { createEffect, createSignal, For, Show } from 'solid-js';
import { Portal } from '@solidjs/web';
import { conditionChipSrc, conditionLabel, rarityIconSrc } from '@market/listing-meta.js';
import { flagSrc } from '@market/locale.js';
import { CONDITIONS, FINISHES, LANGUAGES } from '@market/scan-model.js';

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

function placeMenu(anchor, minWidth = 160, estHeight = 260) {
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
  const options = () => FINISHES.map((entry) => ({
    value: entry.value,
    label: entry.label,
    icon: rarityIconSrc(entry.value),
    iconClass: 'scan-rarity-icon',
    iconWidth: 18,
    iconHeight: 18,
  }));
  const current = () => FINISHES.find((entry) => entry.value === value()) || null;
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
