import { createMemo, createSignal, For, Show } from 'solid-js';
import { fetchExactNameCards, imageSrc, setSlug } from '@market/api.js';
import { FLAG, SET_ICON } from '@market/competitive.js';
import { filterExpansionPrintings } from '@market/decklist-commerce.js';
import { setAbbrev } from '@market/identity.js';
import { cdnFetchUrl } from '@market/image-urls.js';
import { conditionChipSrc } from '@market/listing-meta.js';
import { flagSrc } from '@market/locale.js';
import { expansionCode } from '@market/set-logos.js';
import CardArt from '../CardArt.jsx';
import ExpansionMark from '../ExpansionMark.jsx';
import ThumbZoom from '../ThumbZoom.jsx';
import { dismissWhileOpen } from './ListingLangPick.jsx';

export const SELL_CONDITIONS = [
  { value: 'NM', label: 'Near Mint' },
  { value: 'SP', label: 'Slightly Played' },
  { value: 'MP', label: 'Moderately Played' },
  { value: 'PL', label: 'Played' },
  { value: 'PO', label: 'Poor' },
];

export const SELL_LANGUAGES = ['EN', 'IT', 'DE', 'FR', 'ES', 'PT', 'JP', 'KO', 'ZH'];

export const SELL_FINISHES = [
  { id: 'standard', label: 'Standard', short: 'Std' },
  { id: 'reverse', label: 'Reverse', short: 'Rev' },
  { id: 'holo', label: 'Holo', short: 'Holo' },
];

// Shared per-name printing cache so opening expansion menus on multiple rows is instant.
const printingCache = new Map();

function loadPrintingsForName(name) {
  const key = String(name || '').trim().toLowerCase();
  if (!key) return Promise.resolve([]);
  if (printingCache.has(key)) return printingCache.get(key);
  const promise = fetchExactNameCards(name, { limit: 48 })
    .then((rows) => (Array.isArray(rows) ? rows : []))
    .catch(() => {
      printingCache.delete(key);
      return [];
    });
  printingCache.set(key, promise);
  return promise;
}

function Caret() {
  return (
    <svg class="dsp-caret" viewBox="0 0 12 12" width="10" height="10" aria-hidden="true">
      <path fill="currentColor" d="M2.2 4.2 6 8l3.8-3.8" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill-opacity="0" />
    </svg>
  );
}

/** Color-coded condition chip dropdown (NM / SP / MP / PL / PO). */
export function SellConditionPick(props) {
  const [open, setOpen] = createSignal(false);
  let root;
  dismissWhileOpen(open, setOpen, () => root);
  const current = () => SELL_CONDITIONS.find((c) => c.value === props.value) || SELL_CONDITIONS[0];

  return (
    <div class={['dsp-pick', 'dsp-cond', { 'is-open': open(), 'is-compact': Boolean(props.compact) }]} ref={(el) => { root = el; }}>
      <button
        type="button"
        class="dsp-btn"
        disabled={props.disabled}
        aria-haspopup="listbox"
        aria-expanded={open() ? 'true' : 'false'}
        aria-label={`Condition ${current().label}`}
        onClick={() => !props.disabled && setOpen((v) => !v)}
      >
        <img class="dsp-cond-chip" src={conditionChipSrc(current().value)} alt={current().value} width="34" height="22" draggable="false" />
        <Show when={!props.compact}>
          <span class="dsp-cond-name">{current().label}</span>
        </Show>
        <Caret />
      </button>
      <Show when={open()}>
        <ul class="dsp-menu dsp-menu-cond" role="listbox" aria-label="Condition">
          <For each={SELL_CONDITIONS}>
            {(item) => (
              <li>
                <button
                  type="button"
                  role="option"
                  aria-selected={item.value === props.value ? 'true' : 'false'}
                  onClick={() => {
                    setOpen(false);
                    props.onChange?.(item.value);
                  }}
                >
                  <img class="dsp-cond-chip" src={conditionChipSrc(item.value)} alt={item.value} width="34" height="22" draggable="false" />
                  <span class="dsp-opt-label">{item.label}</span>
                  <Show when={item.value === props.value}><em class="dsp-check" aria-hidden="true">✓</em></Show>
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </div>
  );
}

/** Flag + language code dropdown. */
export function SellLangPick(props) {
  const [open, setOpen] = createSignal(false);
  let root;
  dismissWhileOpen(open, setOpen, () => root);

  return (
    <div class={['dsp-pick', 'dsp-lang', { 'is-open': open(), 'is-compact': Boolean(props.compact) }]} ref={(el) => { root = el; }}>
      <button
        type="button"
        class="dsp-btn"
        disabled={props.disabled}
        aria-haspopup="listbox"
        aria-expanded={open() ? 'true' : 'false'}
        aria-label={`Language ${props.value}`}
        onClick={() => !props.disabled && setOpen((v) => !v)}
      >
        <img class="dsp-flag" src={flagSrc(props.value)} alt="" width="16" height="16" draggable="false" />
        <span class="dsp-lang-code">{props.value}</span>
        <Caret />
      </button>
      <Show when={open()}>
        <ul class="dsp-menu dsp-menu-lang" role="listbox" aria-label="Language">
          <For each={SELL_LANGUAGES}>
            {(code) => (
              <li>
                <button
                  type="button"
                  role="option"
                  aria-selected={code === props.value ? 'true' : 'false'}
                  onClick={() => {
                    setOpen(false);
                    props.onChange?.(code);
                  }}
                >
                  <img class="dsp-flag" src={flagSrc(code)} alt="" width="16" height="16" draggable="false" />
                  <span class="dsp-opt-label">{code}</span>
                  <Show when={code === props.value}><em class="dsp-check" aria-hidden="true">✓</em></Show>
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </div>
  );
}

/** Dark-themed finish picker (Standard / Reverse / Holo). */
export function SellFinishPick(props) {
  const [open, setOpen] = createSignal(false);
  let root;
  dismissWhileOpen(open, setOpen, () => root);
  const current = () => SELL_FINISHES.find((f) => f.id === props.value) || SELL_FINISHES[0];

  return (
    <div class={['dsp-pick', 'dsp-finish', { 'is-open': open(), 'is-compact': Boolean(props.compact) }]} ref={(el) => { root = el; }}>
      <button
        type="button"
        class={['dsp-btn', { 'is-special': current().id !== 'standard' }]}
        disabled={props.disabled}
        aria-haspopup="listbox"
        aria-expanded={open() ? 'true' : 'false'}
        aria-label={`Finish ${current().label}`}
        onClick={() => !props.disabled && setOpen((v) => !v)}
      >
        <span class="dsp-finish-label">
          {current().id !== 'standard' ? '✦ ' : ''}
          {props.compact ? current().short : current().label}
        </span>
        <Caret />
      </button>
      <Show when={open()}>
        <ul class="dsp-menu dsp-menu-finish" role="listbox" aria-label="Finish">
          <For each={SELL_FINISHES}>
            {(item) => (
              <li>
                <button
                  type="button"
                  role="option"
                  aria-selected={item.id === props.value ? 'true' : 'false'}
                  onClick={() => {
                    setOpen(false);
                    props.onChange?.(item.id);
                  }}
                >
                  <span class="dsp-opt-label">{item.id !== 'standard' ? '✦ ' : ''}{item.label}</span>
                  <Show when={item.id === props.value}><em class="dsp-check" aria-hidden="true">✓</em></Show>
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </div>
  );
}

function SetBadgeIcon(props) {
  const [codeImgFailed, setCodeImgFailed] = createSignal(false);
  const isShortCode = () => /^[A-Z0-9_-]{2,6}$/i.test(String(props.setCode || '').trim());
  const codeIconSrc = () => (isShortCode() ? cdnFetchUrl(SET_ICON(props.setCode)) : '');

  return (
    <Show
      when={!props.setFullName && codeIconSrc() && !codeImgFailed()}
      fallback={(
        <span class="dsp-exp-mark-wrap">
          <ExpansionMark setName={props.setFullName || props.setCode} number={props.num} cardId={props.cardId} />
        </span>
      )}
    >
      <img
        class="dsp-set-ico"
        src={codeIconSrc()}
        alt=""
        width="18"
        height="14"
        loading="lazy"
        onError={() => setCodeImgFailed(true)}
      />
    </Show>
  );
}

/**
 * Expansion / Printing dropdown with expansion icon right on the card tile & table row.
 * Lazily loads all catalog printings of `row.name` on open so the seller can switch expansions in 1 click.
 */
export function SellExpansionPick(props) {
  const [open, setOpen] = createSignal(false);
  const [loading, setLoading] = createSignal(false);
  const [options, setOptions] = createSignal([]);
  const [loadedFor, setLoadedFor] = createSignal('');
  const [query, setQuery] = createSignal('');
  const [activeIdx, setActiveIdx] = createSignal(0);
  const [alignRight, setAlignRight] = createSignal(false);
  let root;
  let triggerBtn;
  let searchInput;
  let menuEl;
  let listEl;

  function closeMenu(refocusTrigger = false) {
    setOpen(false);
    setQuery('');
    setActiveIdx(0);
    if (refocusTrigger) queueMicrotask(() => triggerBtn?.focus());
  }

  dismissWhileOpen(open, (val) => {
    if (!val) closeMenu(false);
    else setOpen(true);
  }, () => root);

  const resolveCode = (cand) => {
    const setName = cand?.set || '';
    const slug = setSlug(setName);
    return expansionCode({ slug, name: setName }) || setAbbrev(setName) || '';
  };

  const filtered = createMemo(() => filterExpansionPrintings(options(), query(), resolveCode));

  async function ensureLoaded() {
    const name = props.row?.name || '';
    if (loadedFor() === name && options().length) return;
    setLoading(true);
    const list = await loadPrintingsForName(name);
    setOptions(list);
    setLoadedFor(name);
    setLoading(false);
  }

  function openMenu(initialQuery = '') {
    if (props.disabled) return;
    const rect = triggerBtn?.getBoundingClientRect?.();
    const menuW = Math.min(312, window.innerWidth - 32);
    setAlignRight(Boolean(rect && rect.left + menuW > window.innerWidth - 12 && rect.right - menuW >= 12));
    setQuery(initialQuery);
    setActiveIdx(0);
    setOpen(true);
    queueMicrotask(() => {
      searchInput?.focus();
      if (initialQuery && searchInput) {
        const len = searchInput.value.length;
        searchInput.setSelectionRange(len, len);
      }
    });
    void ensureLoaded();
  }

  function toggle() {
    if (props.disabled) return;
    if (open()) closeMenu(false);
    else openMenu('');
  }

  function pickOption(cand) {
    if (!cand) return;
    closeMenu(false);
    props.onPickPrinting?.(cand);
  }

  function scrollActiveIntoView(idx) {
    queueMicrotask(() => {
      const btn = listEl?.querySelectorAll('.dsp-exp-opt')?.[idx];
      btn?.scrollIntoView({ block: 'nearest' });
    });
  }

  function onTriggerKeyDown(e) {
    if (props.disabled) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      if (!open()) openMenu('');
      return;
    }
    if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      openMenu(e.key);
    }
  }

  function onSearchKeyDown(e) {
    const list = filtered();
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (!list.length) return;
      const next = (activeIdx() + 1) % list.length;
      setActiveIdx(next);
      scrollActiveIntoView(next);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      if (!list.length) return;
      const next = (activeIdx() - 1 + list.length) % list.length;
      setActiveIdx(next);
      scrollActiveIntoView(next);
    } else if (e.key === 'Enter') {
      e.preventDefault();
      if (list.length) pickOption(list[Math.min(activeIdx(), list.length - 1)]);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      if (query()) {
        setQuery('');
        setActiveIdx(0);
      } else {
        closeMenu(true);
      }
    }
  }

  const labelText = () => {
    const setLabel = props.row?.setFullName || props.row?.set || '';
    const num = props.row?.num || '';
    return [setLabel, num].filter(Boolean).join(' ') || 'Select expansion';
  };

  return (
    <div class={['dsp-pick', 'dsp-exp', { 'is-open': open() }]} ref={(el) => { root = el; }}>
      <button
        ref={(el) => { triggerBtn = el; }}
        type="button"
        class="dsp-btn dsp-exp-btn"
        disabled={props.disabled}
        aria-haspopup="listbox"
        aria-expanded={open() ? 'true' : 'false'}
        title={`Change expansion for ${props.row?.name || 'card'} (${labelText()}) — click or start typing`}
        onClick={toggle}
        onKeyDown={onTriggerKeyDown}
      >
        <SetBadgeIcon
          setCode={props.row?.set}
          setFullName={props.row?.setFullName}
          num={props.row?.num}
          cardId={props.row?.cardId}
        />
        <span class="dsp-exp-label">{labelText()}</span>
        <Caret />
      </button>

      <Show when={open()}>
        <div class={['dsp-menu', 'dsp-menu-exp', { 'is-align-right': alignRight() }]} role="dialog" aria-label={`Expansions for ${props.row?.name || 'card'}`} ref={(el) => { menuEl = el; }}>
          <div class="dsp-exp-search">
            <svg class="dsp-exp-search-ico" viewBox="0 0 16 16" width="13" height="13" aria-hidden="true">
              <circle cx="7" cy="7" r="4.8" fill="none" stroke="currentColor" stroke-width="1.5" />
              <path d="m10.7 10.7 3.1 3.1" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
            </svg>
            <input
              ref={(el) => { searchInput = el; }}
              type="text"
              class="dsp-exp-search-input"
              value={query()}
              placeholder="Set, code, #, fa, sir, mb…"
              aria-label={`Filter expansions for ${props.row?.name || 'card'}`}
              onInput={(e) => {
                setQuery(e.currentTarget.value);
                setActiveIdx(0);
              }}
              onKeyDown={onSearchKeyDown}
            />
            <Show when={query().trim().length > 0}>
              <span class="dsp-exp-search-count">{filtered().length}</span>
              <button
                type="button"
                class="dsp-exp-search-clear"
                title="Clear filter"
                aria-label="Clear filter"
                onClick={() => {
                  setQuery('');
                  setActiveIdx(0);
                  searchInput?.focus();
                }}
              >
                ×
              </button>
            </Show>
          </div>
          <div class="dsp-exp-list" role="listbox" ref={(el) => { listEl = el; }}>
            <Show when={!loading()} fallback={<p class="dsp-exp-empty muted">Loading expansions…</p>}>
              <Show
                when={filtered().length > 0}
                fallback={
                  <p class="dsp-exp-empty muted">
                    {options().length > 0 ? `No printings matching “${query().trim()}”.` : 'No other printings found.'}
                  </p>
                }
              >
                <For each={filtered()}>
                  {(cand, idx) => {
                    const selected = () => String(cand.id) === String(props.row?.cardId || '');
                    const highlighted = () => idx() === activeIdx();
                    return (
                      <button
                        type="button"
                        role="option"
                        class={['dsp-exp-opt', { 'is-selected': selected(), 'is-active': highlighted() }]}
                        aria-selected={selected() ? 'true' : 'false'}
                        onMouseEnter={() => setActiveIdx(idx())}
                        onClick={() => pickOption(cand)}
                      >
                        <ThumbZoom
                          src={imageSrc(cand, 'hero') || cand.heroImageUrl || cand.imageUrl || imageSrc(cand, 'grid') || cand.gridImageUrl}
                          full
                          allowNarrow
                          delayMs={60}
                          anchorRect={() => menuEl?.getBoundingClientRect?.() || null}
                          alt={cand.name || cand.set || ''}
                          maxHeight={420}
                        >
                          <span class="dsp-exp-opt-thumb">
                            <CardArt src={imageSrc(cand, 'grid') || cand.imageUrl || cand.gridImageUrl} alt="" />
                          </span>
                        </ThumbZoom>
                        <span class="dsp-exp-mark-wrap">
                          <ExpansionMark setName={cand.set} number={cand.number} cardId={cand.id} />
                        </span>
                        <span class="dsp-exp-opt-text">
                          <strong>{cand.set || 'Set'}</strong>
                          <em class="muted">{cand.number || ''}{cand.rarity ? ` · ${cand.rarity}` : ''}</em>
                        </span>
                        <Show when={selected()}><em class="dsp-check" aria-hidden="true">✓</em></Show>
                      </button>
                    );
                  }}
                </For>
              </Show>
            </Show>
          </div>
        </div>
      </Show>
    </div>
  );
}

/**
 * ScanDesk-style Location combobox: lets the seller pick from their existing
 * inventory locations (`fetchSellerBoxSlots`), pick the suggested deck name,
 * or type a new box/binder/location name.
 */
export function SellLocationPick(props) {
  const [open, setOpen] = createSignal(false);
  const [active, setActive] = createSignal(0);
  let root;
  dismissWhileOpen(open, setOpen, () => root);

  const suggestions = () => {
    const q = String(props.value || '').trim().toLowerCase();
    const seen = new Set();
    const out = [];
    out.push({ name: '', label: 'No location', meta: 'Clear', isNone: true });
    for (const box of props.boxes || []) {
      const name = String(box?.box ?? box ?? '').trim();
      if (!name) continue;
      const key = name.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      if (!q || key.includes(q)) {
        out.push({
          name,
          meta: Number(box?.count || box?.cards || 0) > 0 ? `${Number(box.count || box.cards)} cards` : 'Existing',
        });
      }
    }
    const preset = String(props.deckSuggestion || '').trim();
    if (preset && !seen.has(preset.toLowerCase()) && (!q || preset.toLowerCase().includes(q))) {
      out.push({ name: preset, meta: 'New for deck' });
    }
    return out.slice(0, 10);
  };

  function choose(val) {
    props.onChange?.(val);
    setOpen(false);
  }

  return (
    <div class={['dsp-pick', 'dsp-loc', { 'is-open': open() }]} ref={(el) => { root = el; }}>
      <div class="dsp-loc-wrap">
        <svg class="dsp-loc-ico" viewBox="0 0 20 20" width="13" height="13" aria-hidden="true">
          <path fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round" d="M3 6.5 10 3l7 3.5-7 3.5L3 6.5Zm0 0V14l7 3.5 7-3.5V6.5M10 10v7.5" />
        </svg>
        <input
          type="text"
          class="dsp-loc-input"
          maxlength={64}
          autocomplete="off"
          role="combobox"
          aria-expanded={open() ? 'true' : 'false'}
          aria-autocomplete="list"
          placeholder={props.placeholder || 'No location'}
          value={props.value || ''}
          onFocus={() => { setOpen(true); setActive(0); }}
          onInput={(e) => {
            props.onChange?.(e.currentTarget.value);
            setOpen(true);
            setActive(0);
          }}
          onKeyDown={(e) => {
            const list = suggestions();
            if (open() && list.length) {
              if (e.key === 'ArrowDown') {
                e.preventDefault();
                setActive((i) => Math.min(list.length - 1, i + 1));
                return;
              }
              if (e.key === 'ArrowUp') {
                e.preventDefault();
                setActive((i) => Math.max(0, i - 1));
                return;
              }
              if (e.key === 'Enter' && list[active()]) {
                e.preventDefault();
                choose(list[active()].name);
                return;
              }
            }
            if (e.key === 'Escape') setOpen(false);
          }}
        />
        <Show when={Boolean(String(props.value || '').trim())}>
          <button
            type="button"
            class="dsp-loc-clear"
            aria-label="Clear location"
            onClick={() => props.onChange?.('')}
          >
            ×
          </button>
        </Show>
        <button
          type="button"
          class="dsp-loc-toggle"
          tabindex={-1}
          aria-label="Toggle saved locations"
          onClick={() => setOpen((v) => !v)}
        >
          <Caret />
        </button>
      </div>

      <Show when={open() && suggestions().length > 0}>
        <ul class="dsp-menu dsp-menu-loc" role="listbox" aria-label="Locations">
          <For each={suggestions()}>
            {(item, idx) => (
              <li>
                <button
                  type="button"
                  role="option"
                  class={{ 'is-active': idx() === active(), 'is-none': Boolean(item.isNone) }}
                  aria-selected={String(props.value || '').trim().toLowerCase() === item.name.toLowerCase() ? 'true' : 'false'}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => choose(item.name)}
                >
                  <span class="dsp-opt-label">{item.label || item.name}</span>
                  <span class="dsp-loc-meta muted">{item.meta}</span>
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </div>
  );
}

export const SELL_SHIP_COUNTRIES = [
  'DK', 'DE', 'FR', 'IT', 'ES', 'NL', 'BE', 'AT', 'SE', 'NO', 'FI', 'PL', 'PT', 'IE', 'CH', 'GB', 'US', 'CA', 'JP', 'AU',
];

/** Flag + country code picker for Ships From. */
export function SellCountryPick(props) {
  const [open, setOpen] = createSignal(false);
  let root;
  dismissWhileOpen(open, setOpen, () => root);
  const code = () => String(props.value || 'DK').toUpperCase();

  return (
    <div class={['dsp-pick', 'dsp-country', { 'is-open': open() }]} ref={(el) => { root = el; }}>
      <button
        type="button"
        class="dsp-btn"
        aria-haspopup="listbox"
        aria-expanded={open() ? 'true' : 'false'}
        aria-label={`Ships from ${code()}`}
        onClick={() => setOpen((v) => !v)}
      >
        <img class="dsp-country-flag" src={cdnFetchUrl(FLAG(code()))} alt="" width="18" height="12" draggable="false" />
        <span class="dsp-lang-code">{code()}</span>
        <Caret />
      </button>
      <Show when={open()}>
        <ul class="dsp-menu dsp-menu-country" role="listbox" aria-label="Ships from">
          <For each={SELL_SHIP_COUNTRIES}>
            {(cc) => (
              <li>
                <button
                  type="button"
                  role="option"
                  aria-selected={cc === code() ? 'true' : 'false'}
                  onClick={() => {
                    setOpen(false);
                    props.onChange?.(cc);
                  }}
                >
                  <img class="dsp-country-flag" src={cdnFetchUrl(FLAG(cc))} alt="" width="18" height="12" draggable="false" />
                  <span class="dsp-opt-label">{cc}</span>
                  <Show when={cc === code()}><em class="dsp-check" aria-hidden="true">✓</em></Show>
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </div>
  );
}
