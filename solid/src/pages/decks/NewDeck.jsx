import { createEffect, createSignal, For, Show } from 'solid-js';
import { useLocation, useSearchParams } from '@solidjs/router';
import { useGameNavigate } from '../../lib/game-navigate.js';
import { GAMES } from '@market/game.js';
import { gameThemeStyle } from '@market/game-themes.js';
import '@market/decks.css';
import { GameFilter, GameIcon, GameStrip } from '../../components/SearchToggles.jsx';
import { ChevronLeftIcon } from '../../components/decks/DeckIcons.jsx';
import { DECK_PREVIEW_BANNER } from './preview.js';
import { createDeckForGame, deckHref, isDeckPreview } from './deck-runtime.js';

/** /mypokoin/decks/new?game=<id> — choose a game with GameStrip, then jump straight into the builder. */
export default function NewDeck() {
  const navigate = useGameNavigate();
  const location = useLocation();
  const [params] = useSearchParams();
  const preview = () => isDeckPreview(location.search);

  const [showAll, setShowAll] = createSignal(false);
  const [query, setQuery] = createSignal('');
  let created = false;

  function pickGame(gameId) {
    if (created) return;
    const clean = String(gameId || '').trim().toLowerCase();
    if (!GAMES[clean]) return;
    created = true;
    const deck = createDeckForGame(clean, { preview: preview() });
    navigate(deckHref(`/mypokoin/decks/${deck.id}`, preview()), { replace: true });
  }

  createEffect(() => params.game, (gid) => {
    document.title = 'New deck · Pokoin';
    if (gid && GAMES[String(gid).toLowerCase()]) {
      pickGame(gid);
    }
  });

  const filteredGames = () => {
    const q = query().trim().toLowerCase();
    const list = Object.values(GAMES);
    if (!q) return list;
    return list.filter((g) => g.name.toLowerCase().includes(q) || g.id.includes(q) || g.slug.includes(q));
  };

  return (
    <div class="page desk dk-page dk-new-page">
      <Show when={preview()}>
        <p class="seller-preview-banner" role="status">{DECK_PREVIEW_BANNER}</p>
      </Show>

      <header class="dk-new-head">
        <a class="dk-back-link" href={deckHref('/mypokoin/collection/decks', preview())}>
          <ChevronLeftIcon size={18} />
          <span>My decks</span>
        </a>
        <h1>Choose a game</h1>
      </header>

      <GameStrip
        class="dk-game-strip dk-new-strip"
        ariaLabel="Choose a game"
        value=""
        onSelect={pickGame}
        onAll={() => setShowAll((v) => !v)}
      />

      <Show when={showAll()}>
        <section class="dk-all-panel">
          <GameFilter value={query()} onInput={setQuery} />
          <div class="dk-all-games">
            <For each={filteredGames()}>
              {(g) => (
                <button
                  type="button"
                  class="dk-game-chip"
                  style={gameThemeStyle(g)}
                  onClick={() => pickGame(g.id)}
                >
                  <GameIcon game={g} />
                  <span>{g.name}</span>
                </button>
              )}
            </For>
          </div>
        </section>
      </Show>
    </div>
  );
}
