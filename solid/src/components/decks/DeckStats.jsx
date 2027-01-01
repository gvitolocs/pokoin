import { createMemo, createSignal, For, Show } from 'solid-js';
import { deckStats, drawChanceByTurn, drawOpeningHand } from '@market/decks/deck-stats.js';
import { deckCardImageUrl, labelize } from './deck-format.js';
import { HandIcon } from './DeckIcons.jsx';

const COLOUR_DOT = {
  red: '#ef4444',
  fire: '#ef4444',
  blue: '#3b82f6',
  water: '#3b82f6',
  green: '#22c55e',
  grass: '#22c55e',
  yellow: '#eab308',
  lightning: '#eab308',
  amber: '#f59e0b',
  amethyst: '#a855f7',
  purple: '#a855f7',
  psychic: '#a855f7',
  black: '#94a3b8',
  steel: '#94a3b8',
  darkness: '#64748b',
  emerald: '#10b981',
  ruby: '#f43f5e',
  sapphire: '#38bdf8',
  white: '#f8fafc',
  colorless: '#a1a1aa',
  neutral: '#a1a1aa',
};

function colorSwatch(name) {
  return COLOUR_DOT[String(name || '').toLowerCase()] || '#ffd33d';
}

/** Stats panel: cost curve, colours, kinds, draw odds, and test hand (draw & mulligan). */
export default function DeckStats(props) {
  const [seed, setSeed] = createSignal(1);
  const [extraDraws, setExtraDraws] = createSignal(0);
  const [oddsCopies, setOddsCopies] = createSignal(4);

  const stats = createMemo(() => deckStats(props.deck, props.index));
  const maxBucket = createMemo(() => Math.max(1, ...stats().curve.buckets));
  const colorEntries = createMemo(() => Object.entries(stats().colours).sort((a, b) => b[1] - a[1]));
  const colorTotal = createMemo(() => Math.max(1, colorEntries().reduce((s, [, n]) => s + n, 0)));
  const kindEntries = createMemo(() => Object.entries(stats().kinds).sort((a, b) => b[1] - a[1]));

  const opening = createMemo(() => {
    const size = Math.max(1, Number(props.handSize) || 7);
    return drawOpeningHand(props.deck, props.index, { size, seed: seed() });
  });

  const shownHand = createMemo(() => {
    const base = opening();
    return [...base.hand, ...base.library.slice(0, extraDraws())];
  });

  const canDraw = () => extraDraws() < opening().library.length;

  function mulligan() {
    setSeed((s) => s + 1);
    setExtraDraws(0);
  }

  return (
    <div class="dk-stats">
      <section class="dk-stats-block">
        <header class="dk-stats-head">
          <h4>Cost curve</h4>
          <Show when={stats().curve.withCost > 0}>
            <span class="dk-stats-meta">Avg {stats().avgCost.toFixed(1)}</span>
          </Show>
        </header>
        <div class="dk-curve" role="img" aria-label="Cost curve">
          <For each={stats().curve.buckets}>
            {(count, idx) => (
              <div class="dk-curve-col">
                <span class="dk-curve-val">{count > 0 ? count : ''}</span>
                <div class="dk-curve-track">
                  <div
                    class="dk-curve-bar"
                    style={{ height: `${count > 0 ? Math.max(8, Math.round((count / maxBucket()) * 100)) : 0}%` }}
                  />
                </div>
                <span class="dk-curve-lbl">{stats().curve.labels[idx()]}</span>
              </div>
            )}
          </For>
        </div>
      </section>

      <Show when={colorEntries().length > 0}>
        <section class="dk-stats-block">
          <header class="dk-stats-head">
            <h4>Colours</h4>
          </header>
          <div class="dk-bars">
            <For each={colorEntries()}>
              {([name, count]) => (
                <div class="dk-bar-row">
                  <span class="dk-bar-name">
                    <i class="dk-swatch" style={{ background: colorSwatch(name) }} />
                    {labelize(name)}
                  </span>
                  <div class="dk-bar-track">
                    <div
                      class="dk-bar-fill"
                      style={{
                        width: `${Math.round((count / colorTotal()) * 100)}%`,
                        background: colorSwatch(name),
                      }}
                    />
                  </div>
                  <span class="dk-bar-num">{count}</span>
                </div>
              )}
            </For>
          </div>
        </section>
      </Show>

      <Show when={kindEntries().length > 0}>
        <section class="dk-stats-block">
          <header class="dk-stats-head">
            <h4>Kinds</h4>
          </header>
          <div class="dk-kind-chips">
            <For each={kindEntries()}>
              {([kind, count]) => (
                <span class="dk-kind-chip">
                  <span>{labelize(kind)}</span>
                  <strong>{count}</strong>
                </span>
              )}
            </For>
          </div>
        </section>
      </Show>

      <Show when={opening().deckSize > 0}>
        <section class="dk-stats-block">
          <header class="dk-stats-head">
            <h4>Draw odds</h4>
            <div class="dk-odds-pick" role="group" aria-label="Copies in deck">
              <For each={[1, 2, 3, 4]}>
                {(n) => (
                  <button
                    type="button"
                    class={['dk-mini-chip', { on: oddsCopies() === n }]}
                    aria-pressed={String(oddsCopies() === n)}
                    onClick={() => setOddsCopies(n)}
                  >
                    {n}×
                  </button>
                )}
              </For>
            </div>
          </header>
          <div class="dk-odds-row">
            <For each={[1, 2, 3, 4]}>
              {(turn) => {
                const pct = () => Math.round(drawChanceByTurn(opening().deckSize, oddsCopies(), turn) * 100);
                return (
                  <div class="dk-odds-cell">
                    <span>T{turn}</span>
                    <strong>{pct()}%</strong>
                  </div>
                );
              }}
            </For>
          </div>
        </section>
      </Show>

      <section class="dk-stats-block">
        <header class="dk-stats-head">
          <h4><HandIcon size={15} /> Test hand</h4>
          <div class="dk-hand-actions">
            <button type="button" class="btn ghost dk-btn-sm" disabled={!canDraw()} onClick={() => setExtraDraws((d) => d + 1)}>
              Draw
            </button>
            <button type="button" class="btn ghost dk-btn-sm" disabled={opening().deckSize === 0} onClick={mulligan}>
              Mulligan
            </button>
          </div>
        </header>
        <Show
          when={shownHand().length > 0}
          fallback={<div class="dk-hand-empty">Add cards to draw</div>}
        >
          <div class="dk-hand-grid">
            <For each={shownHand()}>
              {(card) => {
                const img = () => deckCardImageUrl(card?.image);
                return (
                  <div class="dk-hand-card" title={card?.name || ''}>
                    <Show when={img()} fallback={<span>{card?.name || 'Card'}</span>}>
                      <img src={img()} alt={card?.name || ''} loading="lazy" />
                    </Show>
                  </div>
                );
              }}
            </For>
          </div>
        </Show>
      </section>
    </div>
  );
}
