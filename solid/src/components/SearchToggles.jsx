import { createEffect, createSignal, For, Show } from 'solid-js';
import { useLocation } from '@solidjs/router';
import { useGameNavigate } from '../lib/game-navigate.js';
import { GAMES, game, gameIconSrc, gameSiteHref, gameSitePath, gameSwitcherGames, isMarketplaceHomePath, sellerDeskUsesGameOverride, setPreferredGame } from '@market/game.js';
import { gameThemeStyle } from '@market/game-themes.js';
import {
  SEARCH_LANGS,
  flagSrc,
  langMeta,
  searchLangFromPath,
  searchLanguageNavigationPath,
  setPrintLang,
  setSearchLang,
} from '@market/locale.js';
import { printOptionMeta, printOptionsForGame } from '@market/print-config.js';
import { dismissWhileOpen } from '../lib/dismiss.js';
import { focusSelectedOption, handleListboxKeyDown } from '../lib/a11y.js';
import { afterPaint } from '../lib/yield-nav.js';
import { printLangFor, searchLang } from '../stores/locale.js';

function Caret() {
  return (
    <svg class="lang-caret" viewBox="0 0 12 8" width="10" height="7" aria-hidden="true">
      <path fill="currentColor" d="M1.2 1.5h9.6L6 6.8z" />
    </svg>
  );
}

function GlobeIcon(props) {
  return (
    <svg class="print-lang-all" viewBox="0 0 24 24" width={props.size} height={props.size} aria-hidden={props.size ? 'true' : undefined}>
      <path fill="currentColor" d="M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm-1 17.93c-3.95-.49-7-3.85-7-7.93 0-.62.08-1.21.21-1.79L9 15v1c0 1.1.9 2 2 2v1.93zm6.9-2.54c-.26-.81-1-1.39-1.9-1.39h-1v-3c0-.55-.45-1-1-1H8v-2h2c.55 0 1-.45 1-1V7h2c1.1 0 2-.9 2-2v-.41c2.93 1.19 5 4.06 5 7.41 0 2.08-.8 3.97-2.1 5.39z" />
    </svg>
  );
}

/**
 * Card title language (market Chrome.jsx LangToggle). The URL language wins.
 * It renames cards (and shows the western scan in that language when there
 * is one, market/src/lang-scans.js), not the site, so the menu says so
 * ("Card names & scans in") and lists each language in its own script.
 */
export function LangToggle(props = {}) {
  const navigate = useGameNavigate();
  const location = useLocation();
  const [open, setOpen] = createSignal(false);
  let box;
  let trigger;
  let list;
  dismissWhileOpen(open, () => box, () => setOpen(false));
  createEffect(open, (isOpen) => {
    if (!isOpen) return undefined;
    const raf = requestAnimationFrame(() => focusSelectedOption(list));
    return () => cancelAnimationFrame(raf);
  });
  createEffect(() => searchLangFromPath(location.pathname), (fromPath) => {
    if (fromPath && !props.noNavigate) setSearchLang(fromPath);
  });
  const current = () => langMeta(searchLang());
  function pick(code) {
    setSearchLang(code);
    setOpen(false);
    trigger?.focus();
    if (props.noNavigate) return;
    const nextPath = searchLanguageNavigationPath(location.pathname, code);
    if (nextPath !== location.pathname) navigate(`${nextPath}${location.search || ''}`);
  }
  return (
    <div class="lang-toggle" ref={(node) => { box = node; }}>
      <button
        ref={(node) => { trigger = node; }}
        type="button"
        aria-label={`Card names & scans in ${current().native || current().label}`}
        aria-haspopup="listbox"
        aria-expanded={open() ? 'true' : 'false'}
        title={`Card names & scans in ${current().native || current().label}`}
        onClick={() => setOpen((value) => !value)}
      >
        <img src={flagSrc(current().code)} alt="" width="40" height="40" />
        <Caret />
      </button>
      <Show when={open()}>
        <ul
          ref={(node) => { list = node; }}
          class="lang-menu"
          role="listbox"
          aria-label="Card names & scans in"
          onKeyDown={(event) => handleListboxKeyDown(event, list, { onClose: () => setOpen(false), triggerEl: trigger })}
        >
          <li class="lang-menu-head" role="presentation">Card names & scans in</li>
          <For each={SEARCH_LANGS}>
            {(item) => (
              <li role="presentation">
                <button
                  type="button"
                  role="option"
                  aria-selected={(item.code === searchLang()) ? 'true' : 'false'}
                  class={{ 'is-active': item.code === searchLang() }}
                  onClick={() => pick(item.code)}
                >
                  <img src={flagSrc(item.code)} alt="" width="22" height="22" />
                  <span lang={item.code === 'jp' ? 'ja' : item.code === 'zht' ? 'zh-Hant' : item.code}>{item.native || item.label}</span>
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </div>
  );
}

/**
 * Print family chip (market Chrome.jsx PrintLangToggle). One stored choice per
 * game: the header passes the site it sits on, and a caller outside a game
 * route (the scan desk) passes the game whose catalogue it filters. A game with
 * no print editions renders nothing, so its callers gate on `props.gameId` or
 * on `gamePrintConfig` themselves.
 */
export function PrintLangToggle(props = {}) {
  const [open, setOpen] = createSignal(false);
  let box;
  let trigger;
  let list;
  dismissWhileOpen(open, () => box, () => setOpen(false));
  createEffect(open, (isOpen) => {
    if (!isOpen) return undefined;
    const raf = requestAnimationFrame(() => focusSelectedOption(list));
    return () => cancelAnimationFrame(raf);
  });
  const gameId = () => props.gameId || game()?.id;
  const options = () => printOptionsForGame(gameId());
  const activePrint = () => printLangFor(gameId());
  const current = () => printOptionMeta(gameId(), activePrint());
  return (
    <div class="print-lang-toggle" ref={(node) => { box = node; }}>
      <button
        ref={(node) => { trigger = node; }}
        type="button"
        aria-label={`Card print language, ${current().label}`}
        aria-haspopup="listbox"
        aria-expanded={open() ? 'true' : 'false'}
        title={current().label}
        onClick={() => setOpen((value) => !value)}
      >
        <span class="search-lens" aria-hidden="true">
          <span class="search-lens-mark">
            <Show when={current().flag} fallback={<GlobeIcon />}>
              <img src={flagSrc(current().flag)} alt="" />
            </Show>
          </span>
          <svg class="search-go-icon" viewBox="0 0 24 24" width="30" height="30">
            <circle cx="9.2" cy="9.2" r="7.1" fill="none" stroke="currentColor" stroke-width="1.7" />
            <path d="M14.3 14.3 21.2 21.2" fill="none" stroke="currentColor" stroke-width="2.15" stroke-linecap="round" />
          </svg>
        </span>
        <Caret />
      </button>
      <Show when={open()}>
        <ul
          ref={(node) => { list = node; }}
          class="lang-menu"
          role="listbox"
          aria-label="Card print language"
          onKeyDown={(event) => handleListboxKeyDown(event, list, { onClose: () => setOpen(false), triggerEl: trigger })}
        >
          <For each={options()}>
            {(item) => {
              const tag = item.tag || (item.flag ? item.flag.toUpperCase() : 'ALL');
              return (
                <li role="presentation">
                  <button
                    type="button"
                    role="option"
                    aria-selected={(item.code === activePrint()) ? 'true' : 'false'}
                    class={{ 'is-active': item.code === activePrint() }}
                    onClick={() => {
                      setPrintLang(item.code, gameId());
                      setOpen(false);
                      trigger?.focus();
                    }}
                  >
                    <Show when={item.flag} fallback={<GlobeIcon size="22" />}>
                      <img src={flagSrc(item.flag)} alt="" width="22" height="22" />
                    </Show>
                    <span>{item.label}</span>
                    <Show when={tag.toUpperCase() !== String(item.label || '').trim().toUpperCase()}>
                      <em>{tag}</em>
                    </Show>
                  </button>
                </li>
              );
            }}
          </For>
        </ul>
      </Show>
    </div>
  );
}

export function GameIcon(props) {
  const src = () => `url(${gameIconSrc(props.game)})`;
  // A game with no icon file (unknown id) still needs a mark, and an empty
  // url() mask would blank the box out.
  const initial = () => {
    const name = typeof props.game === 'string' ? (GAMES[props.game]?.name || '') : (props.game?.name || '');
    return name ? name[0].toUpperCase() : '•';
  };
  return (
    <Show when={gameIconSrc(props.game)} fallback={<span class="game-icon game-icon-fallback" aria-hidden="true">{initial()}</span>}>
      <span class="game-icon" style={{ '-webkit-mask-image': src(), 'mask-image': src() }} aria-hidden="true" />
    </Show>
  );
}

/** Search field over a list of games. */
export function GameFilter(props) {
  return (
    <div class="game-filter">
      <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" aria-hidden="true">
        <circle cx="10.5" cy="10.5" r="6.5" />
        <path d="m15.5 15.5 5 5" />
      </svg>
      <input
        ref={props.ref}
        type="search"
        class="game-picker-search"
        placeholder={`Search ${Object.keys(GAMES).length} TCGs`}
        aria-label="Search trading card games"
        value={props.value}
        onInput={(event) => props.onInput(event.currentTarget.value)}
      />
    </div>
  );
}

/** What a tap on a game does, wherever the games are listed. */
function useChangeGame() {
  const navigate = useGameNavigate();
  const location = useLocation();
  return (id) => {
    const pathname = location.pathname;
    setPreferredGame(id);
    if (id === game().id) {
      if (id === 'pokemon' && pathname.replace(/\/+$/, '') === '/marketplace') {
        afterPaint(() => navigate('/pokemon/marketplace', { gamePath: true }));
      }
      return;
    }
    if (sellerDeskUsesGameOverride(window.location.hostname, pathname)) {
      return;
    }
    const target = gameSitePath(id, pathname);
    if (isMarketplaceHomePath(target)) {
      afterPaint(() => navigate(target, { gamePath: true }));
      return;
    }
    window.location.assign(gameSiteHref(id, pathname));
  };
}

/** Each call opens the header's game menu, for a list that shows only some games. */
const [menuCalls, setMenuCalls] = createSignal(0);

/**
 * The switcher's games in one row to swipe: one tap instead of two on a phone
 * (marketplace home and the side menu). The last tile opens the whole menu.
 */
export function GameStrip(props) {
  const changeGame = useChangeGame();
  const controlled = () => typeof props.onSelect === 'function';
  const activeId = () => (props.value !== undefined ? props.value : game().id);
  let row;
  createEffect(activeId, () => {
    const active = row?.querySelector('[aria-current="true"], [aria-pressed="true"]');
    // Sideways only: scrollIntoView would move the page too.
    // The first game already stands at the start; measuring it would force a layout in the middle of the first paint.
    if (active && active !== row.firstElementChild) row.scrollLeft = active.offsetLeft - (row.clientWidth - active.offsetWidth) / 2;
  });
  const run = (action) => {
    props.onPick?.();
    action();
  };
  return (
    <nav class={['game-strip', props.class]} aria-label={props.ariaLabel || 'Change game'} ref={(node) => { row = node; }}>
      <For each={gameSwitcherGames()}>
        {(item) => {
          const isCurrent = () => item.id === activeId();
          return (
            <button
              type="button"
              class={['game-strip-tile', { 'is-active': isCurrent() }]}
              style={gameThemeStyle(item)}
              aria-current={!controlled() && isCurrent() ? 'true' : undefined}
              aria-pressed={controlled() ? String(isCurrent()) : undefined}
              onClick={() => run(() => (controlled() ? props.onSelect(item.id) : changeGame(item.id)))}
            >
              <GameIcon game={item} />
              <span>{item.name}</span>
            </button>
          );
        }}
      </For>
      <button
        type="button"
        class="game-strip-tile is-more"
        onClick={() => run(() => (typeof props.onAll === 'function' ? props.onAll() : setMenuCalls((calls) => calls + 1)))}
      >
        <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" aria-hidden="true">
          <path d="M5 12h.01M12 12h.01M19 12h.01" stroke-width="3.4" />
        </svg>
        <span>All {Object.keys(GAMES).length}</span>
      </button>
    </nav>
  );
}

/** Game switcher (market Chrome.jsx GameSelect): another game is another host or path. */
export function GameSelect() {
  const changeGame = useChangeGame();
  const current = () => game();
  const [open, setOpen] = createSignal(false);
  const [expanded, setExpanded] = createSignal(false);
  const [query, setQuery] = createSignal('');
  let box;
  let trigger;
  let list;
  let filterInput;
  const allGames = Object.values(GAMES);
  const featuredGames = gameSwitcherGames();
  const extraGames = allGames.slice(featuredGames.length);
  const close = () => {
    setOpen(false);
    setExpanded(false);
    setQuery('');
  };
  dismissWhileOpen(open, () => box, close);
  createEffect(menuCalls, () => { setOpen(true); }, { defer: true });
  createEffect(open, (isOpen) => {
    if (!isOpen) return undefined;
    const raf = requestAnimationFrame(() => focusSelectedOption(list));
    return () => cancelAnimationFrame(raf);
  });
  createEffect(expanded, (isExpanded) => {
    if (!isExpanded || !open()) return undefined;
    // On a touch screen the keyboard would cover the games that just appeared.
    if (!window.matchMedia('(pointer: fine)').matches) return undefined;
    const raf = requestAnimationFrame(() => filterInput?.focus());
    return () => cancelAnimationFrame(raf);
  });
  const filtering = () => query().trim().length > 0;
  const filteredGames = () => {
    const q = query().trim().toLowerCase();
    if (!q) return allGames;
    return allGames.filter((item) => item.name.toLowerCase().includes(q) || item.id.includes(q) || item.slug.includes(q));
  };
  function toggleExpanded() {
    setExpanded((prev) => {
      if (prev) setQuery('');
      return !prev;
    });
  }
  function pick(id) {
    close();
    changeGame(id);
  }
  const renderGameButton = (item) => (
    <button
      type="button"
      role="option"
      data-game={item.id}
      style={gameThemeStyle(item)}
      aria-selected={(item.id === current().id) ? 'true' : 'false'}
      class={{ 'is-active': item.id === current().id }}
      onClick={() => pick(item.id)}
    >
      <GameIcon game={item} />
      <span class="game-menu-name">{item.name}</span>
    </button>
  );
  return (
    <div class="game-select" ref={(node) => { box = node; }}>
      <button
        ref={(node) => { trigger = node; }}
        type="button"
        style={gameThemeStyle(current())}
        aria-label={`Game, ${current().name}`}
        aria-haspopup="listbox"
        aria-expanded={open() ? 'true' : 'false'}
        title={current().name}
        onClick={() => setOpen((value) => !value)}
      >
        <GameIcon game={current()} />
        <Caret />
      </button>
      <Show when={open()}>
        <ul
          ref={(node) => { list = node; }}
          class={['lang-menu', 'game-menu', { 'is-expanded': expanded() }]}
          role="listbox"
          aria-label="Game"
          onKeyDown={(event) => {
            if (event.target === filterInput) {
              if (event.key === 'ArrowDown') {
                event.preventDefault();
                list?.querySelector('[role="option"]:not([disabled])')?.focus();
              } else if (event.key === 'Escape') {
                event.preventDefault();
                event.stopPropagation();
                close();
                trigger?.focus();
              }
              return;
            }
            handleListboxKeyDown(event, list, { onClose: close, triggerEl: trigger });
          }}
        >
          <li class="game-menu-filter-row" role="presentation">
            <GameFilter ref={(node) => { filterInput = node; }} value={query()} onInput={setQuery} />
          </li>
          <Show
            when={!filtering()}
            fallback={(
              <For each={filteredGames()} fallback={<li class="game-menu-none" role="presentation">No TCG called “{query().trim()}”</li>}>
                {(item) => (
                  <li role="presentation">
                    {renderGameButton(item)}
                  </li>
                )}
              </For>
            )}
          >
            <For each={featuredGames}>
              {(item) => (
                <li role="presentation">
                  {renderGameButton(item)}
                </li>
              )}
            </For>
            <li
              class="game-menu-extra-wrap"
              role="presentation"
              aria-hidden={expanded() ? undefined : 'true'}
            >
              <div class="game-menu-extra-inner" inert={expanded() ? undefined : true}>
                <ul class="game-menu-extra-grid" role="presentation">
                  <For each={extraGames}>
                    {(item) => (
                      <li role="presentation">
                        {renderGameButton(item)}
                      </li>
                    )}
                  </For>
                </ul>
              </div>
            </li>
            <li class="game-menu-more-slot" role="presentation">
              <button
                type="button"
                class={['game-menu-more-btn', { 'is-expanded': expanded() }]}
                aria-expanded={expanded() ? 'true' : 'false'}
                onClick={toggleExpanded}
              >
                <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                  <path d="m6 9 6 6 6-6" />
                </svg>
                <span>{expanded() ? 'Show less' : `${extraGames.length} more TCGs`}</span>
              </button>
            </li>
          </Show>
        </ul>
      </Show>
    </div>
  );
}
