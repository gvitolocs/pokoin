import { createEffect, createMemo, createSignal, For, Show } from 'solid-js';
import { useLocation, useParams } from '@solidjs/router';
import { useGameNavigate } from '../../lib/game-navigate.js';
import { getFormatRules } from '@market/decks/deck-rules.js';
import { GAMES } from '@market/game.js';
import { gameThemeStyle } from '@market/game-themes.js';
import '@market/decks.css';
import { GameIcon } from '../../components/SearchToggles.jsx';
import DeckStats from '../../components/decks/DeckStats.jsx';
import DeckMoney from '../../components/decks/DeckMoney.jsx';
import { countDeckCards, deckCardImageUrl, deckFanImages, groupDeckItems } from '../../components/decks/deck-format.js';
import { ChartIcon, CopyIcon } from '../../components/decks/DeckIcons.jsx';
import { DECK_PREVIEW_BANNER } from './preview.js';
import { createDeckForGame, deckHref, fetchDeckPrices, fetchSharedDeck, isDeckPreview, loadDeckIndex } from './deck-runtime.js';

/** /decks/:shareId — public read-only shared deck with "Copy to my decks". */
export default function SharedDeck() {
  const params = useParams();
  const location = useLocation();
  const navigate = useGameNavigate();
  const preview = () => isDeckPreview(location.search);

  const [deck, setDeck] = createSignal(null);
  const [loading, setLoading] = createSignal(true);
  const [err, setErr] = createSignal('');
  const [index, setIndex] = createSignal(null);
  const [prices, setPrices] = createSignal({});
  const [showStats, setShowStats] = createSignal(false);

  createEffect(() => params.shareId, (shareId) => {
    if (!shareId) return undefined;
    let cancelled = false;
    setLoading(true);
    setErr('');
    fetchSharedDeck(shareId, preview())
      .then((res) => {
        if (cancelled) return;
        const found = res?.deck || null;
        if (!found) {
          setErr('Deck not found');
          setLoading(false);
          return;
        }
        setDeck(found);
        document.title = `${found.name || 'Shared deck'} · Pokoin`;
        setLoading(false);
        loadDeckIndex(found.game, { preview: preview() })
          .then((idx) => { if (!cancelled) setIndex(idx); })
          .catch(() => {});
        const ids = [...new Set((found.items || []).map((i) => String(i.cardId || '')).filter(Boolean))];
        if (ids.length) {
          fetchDeckPrices(ids, found.game, preview())
            .then((map) => { if (!cancelled) setPrices(map || {}); })
            .catch(() => {});
        }
      })
      .catch(() => {
        if (!cancelled) {
          setErr('Deck not found');
          setLoading(false);
        }
      });
    return () => { cancelled = true; };
  });

  const gameMeta = createMemo(() => {
    const id = deck()?.game || 'pokemon';
    return GAMES[id] || { id, name: id };
  });

  const format = createMemo(() => getFormatRules(deck()?.game, deck()?.format));
  const grouped = createMemo(() => groupDeckItems(deck()));
  const fan = createMemo(() => deckFanImages(deck(), index()));
  const totalPkn = createMemo(() => {
    const d = deck();
    if (!d) return 0;
    return (d.items || []).reduce((sum, i) => {
      if (String(i.section || '').toLowerCase() === 'bench') return sum;
      return sum + (Number(prices()[String(i.cardId)]) || 0) * (Number(i.qty) || 0);
    }, 0);
  });

  function copyToMyDecks() {
    const d = deck();
    if (!d) return;
    const copy = createDeckForGame(d.game, {
      name: d.name || 'Shared deck',
      format: d.format,
      items: (d.items || []).map((i) => ({ ...i })),
      preview: preview(),
    });
    navigate(deckHref(`/mypokoin/decks/${copy.id}`, preview()));
  }

  return (
    <div class="page desk dk-page dk-shared-page" style={deck() ? gameThemeStyle(gameMeta()) : undefined}>
      <Show when={preview()}>
        <p class="seller-preview-banner" role="status">{DECK_PREVIEW_BANNER}</p>
      </Show>

      <Show when={!loading()} fallback={<div class="dk-browser-state">Loading…</div>}>
        <Show when={deck()} fallback={(
          <div class="dk-not-found">
            <h1>{err() || 'Deck not found'}</h1>
            <a class="btn" href="/marketplace">Browse marketplace</a>
          </div>
        )}>
          {(d) => (
            <>
              <section class="dk-shared-hero">
                <div class="dk-tile-fan dk-shared-fan" aria-hidden="true">
                  <For each={fan().slice(0, 3)}>
                    {(src, idx) => (
                      <div class={`dk-tile-fan-card is-pos-${idx()}`}>
                        <img src={src} alt="" />
                      </div>
                    )}
                  </For>
                </div>

                <div class="dk-shared-info">
                  <div class="dk-chips">
                    <span class="dk-chip dk-chip-game">
                      <GameIcon game={gameMeta()} />
                      <span>{gameMeta().name}</span>
                    </span>
                    <Show when={format()?.name}><span class="dk-chip">{format().name}</span></Show>
                    <span class="dk-chip">{countDeckCards(d())} cards</span>
                  </div>
                  <h1>{d().name || 'Shared deck'}</h1>
                  <Show when={totalPkn() > 0}>
                    <DeckMoney pkn={totalPkn()} />
                  </Show>
                  <div class="dk-shared-actions">
                    <button type="button" class="btn" onClick={copyToMyDecks}>
                      <CopyIcon size={15} />
                      <span>Copy to my decks</span>
                    </button>
                    <button
                      type="button"
                      class={['btn ghost', { on: showStats() }]}
                      onClick={() => setShowStats((v) => !v)}
                    >
                      <ChartIcon size={15} />
                      <span>Stats</span>
                    </button>
                  </div>
                </div>
              </section>

              <Show when={showStats()}>
                <div class="dk-shared-stats">
                  <DeckStats deck={d()} index={index()} />
                </div>
              </Show>

              <div class="dk-shared-sections">
                <For each={[...(format().sections || [])]}>
                  {(sec) => {
                    const rows = () => grouped().get(sec.key) || [];
                    return (
                      <Show when={rows().length > 0}>
                        <section class="dk-shared-sec">
                          <h2>
                            <span>{sec.label}</span>
                            <em class="dk-section-badge">{rows().reduce((s, r) => s + (Number(r.qty) || 0), 0)}</em>
                          </h2>
                          <div class="dk-shared-grid">
                            <For each={rows()}>
                              {(item) => {
                                const img = () => deckCardImageUrl(item.image || index()?.byKey?.get(item.key)?.image);
                                const unitPkn = () => Number(prices()[String(item.cardId)]) || 0;
                                return (
                                  <article class="dk-shared-card">
                                    <div class="dk-card-art">
                                      <Show when={img()} fallback={<span class="dk-card-fallback">{item.name}</span>}>
                                        <img src={img()} alt={item.name} loading="lazy" />
                                      </Show>
                                      <span class="dk-shared-qty">×{item.qty}</span>
                                    </div>
                                    <div class="dk-card-cap">
                                      <span class="dk-card-name">{item.name}</span>
                                      <Show when={unitPkn() > 0}>
                                        <DeckMoney pkn={unitPkn() * item.qty} compact />
                                      </Show>
                                    </div>
                                  </article>
                                );
                              }}
                            </For>
                          </div>
                        </section>
                      </Show>
                    );
                  }}
                </For>
              </div>
            </>
          )}
        </Show>
      </Show>
    </div>
  );
}
