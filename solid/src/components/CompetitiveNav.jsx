import { createEffect, createSignal, For, Show } from 'solid-js';
import { useLocation } from '@solidjs/router';
import {
  COMPETITIVE_GAMES,
  COMP_NAV,
  FLAG,
  SPRITE,
  cleanFormatLabel,
  fetchCompetitiveOverview,
  formatUpdatedAt,
  isCodeOnlyCardName,
  limitlessUrl,
  placeSuffix,
  placeTierClass,
} from '@market/competitive.js';
import { gameThemeStyle } from '@market/game-themes.js';
import CardArt from './CardArt.jsx';
import { GameIcon } from './SearchToggles.jsx';
import { PageHead } from './Desk.jsx';
import { GAMES, game, gameHref, isPokemonGame } from '@market/game.js';

/** Solid 2.0 async helper: tracks `source()` and runs `fetcher(key)` with cancellation. */
export function useAsync(source, fetcher) {
  const [data, setData] = createSignal(undefined);
  const [loading, setLoading] = createSignal(true);
  const [error, setError] = createSignal(null);
  let seq = 0;

  createEffect(source, (key) => {
    const token = ++seq;
    if (key === undefined || key === null || key === false) {
      setLoading(false);
      setData(undefined);
      return;
    }
    setLoading(true);
    setError(null);
    let cancelled = false;
    Promise.resolve(fetcher(key)).then(
      (value) => {
        if (cancelled || token !== seq) return;
        setData(() => value);
        setLoading(false);
      },
      (err) => {
        if (cancelled || token !== seq) return;
        setError(err);
        setLoading(false);
      },
    );
    return () => {
      cancelled = true;
    };
  });

  return { data, loading, error };
}

/** Head, TCG switcher, and section tabs shared by the competitive pages. */
export default function CompetitiveNav(props) {
  const location = useLocation();
  const activeGame = () => game();
  const overview = useAsync(() => activeGame().id, () => fetchCompetitiveOverview());
  const title = () => {
    const active = COMP_NAV.find((row) => row.match(location.pathname));
    const base = !active || active.label === 'Overview' ? 'Competitive' : active.label;
    return isPokemonGame() ? base : `${activeGame().name} ${base}`;
  };
  const limitlessLink = () => (
    <a
      class="comp-source-link"
      href={limitlessUrl(props.sourceUrl, activeGame().id)}
      target="_blank"
      rel="noopener noreferrer"
    >
      Limitless
    </a>
  );
  const lede = () => {
    if (props.lede) return props.lede;
    const ov = overview.data();
    if (!ov) {
      return (
        <>
          {activeGame().name} tournament database · Updated daily from{' '}
          {limitlessLink()}
        </>
      );
    }
    return (
      <>
        {cleanFormatLabel(ov.formatLabel) || cleanFormatLabel(ov.format) || activeGame().name} · {formatUpdatedAt(ov.updatedAt)} from{' '}
        {limitlessLink()}
      </>
    );
  };
  let gameNav;
  createEffect(() => activeGame().id, () => {
    const nav = gameNav;
    if (!nav) return;
    const active = nav.querySelector('[aria-current="page"]');
    if (!active) return;
    // On the sideways scroller (<900px) bring the active game into view by
    // writing scrollLeft directly — never scrollIntoView, which would also
    // shift the page vertically. A no-op on the desktop row that cannot scroll.
    const target = active.offsetLeft - (nav.clientWidth - active.offsetWidth) / 2;
    nav.scrollLeft = Math.max(0, target);
  });
  return (
    <>
      <PageHead kicker="Play" title={title()} lede={lede()} />
      <nav class="comp-games" aria-label="Trading card games" ref={(node) => { gameNav = node; }}>
        <For each={COMPETITIVE_GAMES}>
          {(row) => {
            const on = () => row.id === activeGame().id;
            const full = () => GAMES[row.id] || row;
            return (
              <a
                class={['comp-game-tile', { 'is-active': on() }]}
                href={row.href}
                style={gameThemeStyle(full())}
                aria-current={on() ? 'page' : undefined}
              >
                <GameIcon game={full()} />
                <span>{row.name}</span>
              </a>
            );
          }}
        </For>
      </nav>
      <nav class="comp-tabs" aria-label="Competitive">
        <For each={COMP_NAV}>
          {(row) => (
            <a class={{ on: row.match(location.pathname) }} href={gameHref(row.to)}>{row.label}</a>
          )}
        </For>
      </nav>
    </>
  );
}

/** Country flag sprite; nothing without a code. */
export function Flag(props) {
  return (
    <Show when={props.cc}>
      <CardArt class="comp-flag" src={FLAG(props.cc)} alt={props.cc} fallback="hide" />
    </Show>
  );
}

/** One or more Pokemon sprites for a deck archetype. */
export function Sprite(props) {
  const list = () => {
    if (Array.isArray(props.sprites) && props.sprites.length) return props.sprites;
    if (Array.isArray(props.deck?.sprites) && props.deck.sprites.length) return props.deck.sprites;
    const single = props.sprite || props.deck?.sprite;
    return single ? [single] : [];
  };
  return (
    <Show when={list().length}>
      <span class="comp-sprites">
        <For each={list()}>
          {(name) => <CardArt class="comp-sprite" src={SPRITE(name)} alt="" fallback="hide" />}
        </For>
      </span>
    </Show>
  );
}

/** Simple pagination bar shared across list views. */
export function Pager(props) {
  return (
    <Show when={(props.totalPages || 1) > 1}>
      <div class="shop-toolbar comp-pager">
        <button
          type="button"
          class="btn"
          disabled={props.page <= 1}
          onClick={() => props.onPage(Math.max(1, props.page - 1))}
        >
          Previous
        </button>
        <span class="muted">
          Page {props.page} of {props.totalPages}
        </span>
        <button
          type="button"
          class="btn"
          disabled={props.page >= props.totalPages}
          onClick={() => props.onPage(Math.min(props.totalPages, props.page + 1))}
        >
          Next
        </button>
      </div>
    </Show>
  );
}

/** Loading state shown while competitive API data is fetched. */
export function CompLoading(props) {
  return <p class="status muted">{props.children || 'Loading competitive data…'}</p>;
}

/** Error or not-found fallback for competitive detail routes. */
export function NotInSnapshot(props) {
  return (
    <div class="page desk comp-page">
      <CompetitiveNav />
      <p class="status error">{props.children}</p>
    </div>
  );
}

/** One card of a deck or a set: picture, name, number and how much it is played. */
export function CompCardTile(props) {
  const codeOnly = () => isCodeOnlyCardName(props.name, props.set, props.num);
  const played = () => [
    props.count ? `×${props.count}` : '',
    props.share ? `${Math.round(Number(props.share))}%` : '',
  ].filter(Boolean).join(' · ');
  return (
    <a class="comp-card-tile" href={props.href}>
      <div class="comp-card-art">
        <CardArt src={props.src} alt={props.name} />
      </div>
      <Show when={!codeOnly()} fallback={<span class="comp-card-code">{props.name}</span>}>
        <strong class="comp-card-name" title={props.name}>{props.name}</strong>
        <Show when={props.note || props.num}>
          <span class="comp-card-num">{props.note || props.num}</span>
        </Show>
      </Show>
      <Show when={played()}>
        <span class="comp-card-qty">{played()}</span>
      </Show>
    </a>
  );
}

/** A decklist we have no cards for: where it is, and nothing that needs cards. */
export function EmptyDecklistPanel(props) {
  return (
    <div class="deck-hero-commerce comp-empty-panel">
      <h2 class="comp-empty-title">No cards yet</h2>
      <div class="comp-empty-actions">
        <Show when={props.limitlessHref}>
          <a class="btn" href={props.limitlessHref} target="_blank" rel="noopener noreferrer">
            Open at Limitless ↗
          </a>
        </Show>
        <Show when={props.archetypeHref}>
          <a class="btn ghost" href={props.archetypeHref}>
            {props.archetypeLabel || 'View the archetype'}
          </a>
        </Show>
      </div>
    </div>
  );
}

/** Gold / Silver / Bronze placement badge for 1st, 2nd, 3rd (and clean pill for 4th+). */
export function PlaceBadge(props) {
  const num = () => parseInt(String(props.place ?? ''), 10);
  const text = () => {
    if (props.label) return props.label;
    const n = num();
    if (!Number.isFinite(n) || n <= 0) return '—';
    return props.compact ? String(n) : `${n}${placeSuffix(n)}`;
  };
  return (
    <Show when={props.place != null && props.place !== ''} fallback={<span class="muted">—</span>}>
      <span class={`comp-place-badge ${placeTierClass(num())}${props.compact ? ' is-compact' : ''}`}>
        {text()}
      </span>
    </Show>
  );
}
