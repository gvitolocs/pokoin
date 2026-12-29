import { createEffect, createSignal, For, Show, Switch, Match } from 'solid-js';
import { Portal } from '@solidjs/web';
import { focusSelectedOption, handleListboxKeyDown } from '../lib/a11y.js';

/**
 * The attribute icons a filter row can lead with. A native `<option>` cannot
 * hold an image, so these paint where a `<select>` used to name the choice.
 * Each is a fresh clone: a shared node would only render in one place at a time.
 */
const GLYPHS = {
  globe: () => (
    <>
      <circle cx="12" cy="12" r="8.6" />
      <path d="M3.6 12h16.8" />
      <path d="M12 3.4c2.3 2.5 3.5 5.4 3.5 8.6s-1.2 6.1-3.5 8.6c-2.3-2.5-3.5-5.4-3.5-8.6S9.7 5.9 12 3.4Z" />
    </>
  ),
  sparkle: () => (
    <>
      <path d="M11 4.2 12.7 9l4.8 1.7-4.8 1.7L11 17.2 9.3 12.4 4.5 10.7 9.3 9Z" />
      <path d="M17.6 14.4l.8 2.2 2.2.8-2.2.8-.8 2.2-.8-2.2-2.2-.8 2.2-.8Z" />
    </>
  ),
  official: () => (
    <>
      <path d="M12 3.3 19 5.9v5.6c0 4-2.8 7.3-7 9.1-4.2-1.8-7-5.1-7-9.1V5.9Z" />
      <path d="M8.9 12.1l2.2 2.2 4.1-4.5" />
    </>
  ),
  number: () => (
    <>
      <path d="M9.4 4.2 7.9 19.8M16.1 4.2l-1.5 15.6M4.4 9.3h14.9M4 14.7h14.9" />
    </>
  ),
  alpha: () => (
    <>
      <path d="M4.2 6.4h9.2M4.2 11.8h6.4M4.2 17.2h3.6" />
      <path d="M17.4 5.6v12.6M14.2 15.2l3.2 3.2 3.2-3.2" />
    </>
  ),
  'price-asc': () => (
    <>
      <path d="M12 19.8V4.6M6.4 10.2 12 4.6l5.6 5.6" />
      <path d="M4.6 21.4h14.8" />
    </>
  ),
  'price-desc': () => (
    <>
      <path d="M12 4.2v15.2M6.4 13.8 12 19.4l5.6-5.6" />
      <path d="M4.6 21.4h14.8" />
    </>
  ),
  movers: () => (
    <>
      <path d="M13.6 3.1 5.7 13.6h4.9l-1.4 7.3 8-10.5h-4.9Z" />
    </>
  ),
  card: () => (
    <>
      <rect x="6" y="3.4" width="12" height="17.2" rx="2.2" />
      <path d="M9 8.4h6M9 12.2h4.2" />
    </>
  ),
  layers: () => (
    <>
      <path d="M12 3.5 3.9 8 12 12.5 20.1 8Z" />
      <path d="M3.9 12.9 12 17.4l8.1-4.5" />
      <path d="M3.9 16.9 12 21.4l8.1-4.5" />
    </>
  ),
  coin: () => (
    <>
      <circle cx="12" cy="12" r="8.5" />
      <circle cx="12" cy="12" r="3.6" />
    </>
  ),
  'no-price': () => (
    <>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M6.1 17.9 17.9 6.1" />
    </>
  ),
};

function FilterGlyph(props) {
  const draw = () => GLYPHS[props.name];
  return (
    <Show when={draw()}>
      {(glyph) => (
        <svg
          class={['filter-menu-glyph', props.class, { 'is-muted': props.muted }]}
          viewBox="0 0 24 24"
          width="16"
          height="16"
          fill="none"
          stroke="currentColor"
          stroke-width="1.8"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          {glyph()}
        </svg>
      )}
    </Show>
  );
}

/** An option's mark: its own node, then an asset, then a stroke glyph. */
function OptionIcon(props) {
  const option = () => props.option || {};
  return (
    <Switch fallback={<FilterGlyph name={option().icon} muted={option().iconMuted} class={option().iconClass} />}>
      <Match when={option().renderIcon}>{option().renderIcon()}</Match>
      <Match when={option().iconSrc}>
        <img
          src={option().iconSrc}
          alt=""
          width="16"
          height="16"
          class={['filter-menu-img', option().iconClass, { 'is-muted': option().iconMuted }]}
        />
      </Match>
    </Switch>
  );
}

function Caret() {
  return (
    <svg class="filter-menu-caret" viewBox="0 0 12 8" width="10" height="7" aria-hidden="true">
      <path fill="currentColor" d="M1.2 1.5h9.6L6 6.8z" />
    </svg>
  );
}

/** Align a portal menu on its trigger, flipped and capped inside the viewport. */
function placeMenu(anchor, minWidth, estHeight) {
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
 * A `<select>` that can show an icon: one dark, keyboard-driven listbox for every
 * filter on the search, artist, species and set desks. Same contract as the
 * native control it replaces — `value` plus `onChange(next)` — so a page keeps its
 * own signals, and the option list may arrive after the value (back restore).
 *
 * `options` rows are `{ value, label, iconSrc?, icon?, iconMuted?, iconClass?,
 * renderIcon?, tag? }`: `renderIcon` for a component, `iconSrc` for an asset under
 * market/public, `icon` for one of the stroke glyphs above.
 */
export default function FilterMenu(props) {
  const [open, setOpen] = createSignal(false);
  const [pos, setPos] = createSignal(null);
  let trigger = null;
  let menu = null;

  const options = () => props.options || [];
  // Like a native select: a value with no option shows the first one.
  const current = () => options().find((option) => option.value === props.value) || options()[0] || null;
  const text = () => current()?.label || props.placeholder || '';
  const name = () => props.name || text();
  const label = () => props.ariaLabel || (text() ? `${name()}, ${text()}` : name());

  const closeMenu = () => setOpen(false);
  const openMenu = () => {
    setPos(placeMenu(trigger, props.minWidth || 200, 28 + options().length * 30));
    setOpen(true);
  };
  const toggleMenu = (event) => {
    event.stopPropagation();
    if (open()) closeMenu();
    else openMenu();
  };
  const pick = (value) => {
    closeMenu();
    trigger?.focus();
    if (value !== props.value) props.onChange?.(value);
  };

  createEffect(open, (isOpen) => {
    if (!isOpen) return undefined;
    const raf = requestAnimationFrame(() => focusSelectedOption(menu));
    const onDocDown = (event) => {
      if (trigger?.contains(event.target) || menu?.contains(event.target)) return;
      closeMenu();
    };
    const onKey = (event) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      event.stopPropagation();
      closeMenu();
      trigger?.focus();
    };
    // The menu is fixed to the viewport, so any scroll that moves its trigger
    // away (or inside the menu itself) must not leave it hanging over the grid.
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

  const tagOf = (option) => {
    const tag = String(option?.tag || '').trim();
    return tag && tag.toUpperCase() !== String(option?.label || '').trim().toUpperCase() ? tag : '';
  };

  return (
    <>
      <button
        ref={(el) => { trigger = el; }}
        type="button"
        class={['filter-menu-btn', props.class, { 'is-active': props.active, 'is-open': open() }]}
        aria-haspopup="listbox"
        aria-expanded={open() ? 'true' : 'false'}
        aria-label={label()}
        title={props.title || text()}
        onClick={toggleMenu}
      >
        <OptionIcon option={current()} />
        <span class="filter-menu-label">{text()}</span>
        <Caret />
      </button>
      <Show when={open() && pos()}>
        {(box) => (
          <Portal mount={document.body}>
            <div
              ref={(el) => { menu = el; }}
              class={['filter-menu-pop', props.menuClass]}
              role="listbox"
              aria-label={label()}
              style={{
                left: `${box().left}px`,
                top: `${box().top}px`,
                'min-width': `${box().minWidth}px`,
                'max-height': `${box().maxHeight}px`,
              }}
              onMouseDown={(event) => event.stopPropagation()}
              onKeyDown={(event) => handleListboxKeyDown(event, menu, { onClose: closeMenu, triggerEl: trigger })}
            >
              <For each={options()}>
                {(option) => {
                  const selected = () => option.value === props.value;
                  return (
                    <button
                      type="button"
                      role="option"
                      aria-selected={selected() ? 'true' : 'false'}
                      class={['filter-menu-opt', { on: selected() }]}
                      onClick={() => pick(option.value)}
                    >
                      <OptionIcon option={option} />
                      <span class="filter-menu-opt-label">{option.label}</span>
                      <Show when={tagOf(option)}>
                        {(tag) => <em class="filter-menu-tag">{tag()}</em>}
                      </Show>
                      <Show when={selected()}>
                        <span class="filter-menu-check" aria-hidden="true">✓</span>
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
