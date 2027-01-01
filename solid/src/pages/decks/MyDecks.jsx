import { createEffect, createMemo, createSignal, For, onCleanup, Show } from 'solid-js';
import { useLocation } from '@solidjs/router';
import { useGameNavigate } from '../../lib/game-navigate.js';
import { checkDeck, getFormatRules } from '@market/decks/deck-rules.js';
import { deckOwnership } from '@market/decks/deck-owned.js';
import { GAMES, gameSwitcherGames } from '@market/game.js';
import { gameThemeStyle } from '@market/game-themes.js';
import '@market/decks.css';
import { GameIcon, GameStrip } from '../../components/SearchToggles.jsx';
import DeckTile from '../../components/decks/DeckTile.jsx';
import DeckTextModal from '../../components/decks/DeckTextModal.jsx';
import DeckShareModal from '../../components/decks/DeckShareModal.jsx';
import {
  countDeckCards,
  deckFanImages,
  ownedShareLabel,
  primarySectionProgress,
  ruleStateOf,
  saveStatusLabel,
} from '../../components/decks/deck-format.js';
import { ImportIcon, PlusIcon, SearchIcon, UndoIcon } from '../../components/decks/DeckIcons.jsx';
import { DECK_PREVIEW_BANNER } from './preview.js';
import {
  createDeckForGame,
  deckHref,
  fetchDeckPrices,
  getDeckOwnedCounts,
  isDeckPreview,
  loadDeckIndex,
  useDeckStore,
} from './deck-runtime.js';

const UNDO_DELETE_MS = 6000;

/** My decks grid panel rendered inside /mypokoin/collection/decks. */
export function MyDecksPanel(props) {
  const navigate = useGameNavigate();
  const location = useLocation();
  const preview = () => props.preview ?? isDeckPreview(location.search);
  const { store, state, dispose } = useDeckStore(preview());

  const [query, setQuery] = createSignal('');
  const [gameFilter, setGameFilter] = createSignal('');
  const [indices, setIndices] = createSignal({});
  const [prices, setPrices] = createSignal({});
  const [importOpen, setImportOpen] = createSignal(false);
  const [shareTarget, setShareTarget] = createSignal(null);
  const [pendingDelete, setPendingDelete] = createSignal(null);
  const [showAllGames, setShowAllGames] = createSignal(false);
  let deleteTimer = 0;

  onCleanup(() => {
    dispose();
    if (pendingDelete()) {
      window.clearTimeout(deleteTimer);
      void store.deleteDeck(pendingDelete().deck.id);
    }
  });

  const visibleEntries = createMemo(() => {
    const delId = pendingDelete()?.deck?.id || '';
    return (state().decks || []).filter((entry) => entry.deck.id !== delId && entry.localId !== delId);
  });

  createEffect(() => visibleEntries().length, (count) => { props.onCount?.(count); });

  // Load indexes and prices for visible deck games lazily.
  createEffect(() => visibleEntries().map((e) => e.deck.game).join(','), () => {
    const entries = visibleEntries();
    const games = [...new Set(entries.map((e) => e.deck.game))];
    for (const gid of games) {
      if (indices()[gid]) continue;
      loadDeckIndex(gid, { preview: preview() })
        .then((idx) => setIndices((prev) => ({ ...prev, [gid]: idx })))
        .catch(() => {});
    }
    const cardIds = [...new Set(entries.flatMap((e) => (e.deck.items || []).map((i) => String(i.cardId || ''))).filter(Boolean))];
    if (cardIds.length) {
      fetchDeckPrices(cardIds, games[0] || 'pokemon', preview())
        .then((map) => setPrices((prev) => ({ ...prev, ...map })))
        .catch(() => {});
    }
  });

  const showFilters = () => visibleEntries().length >= 8;
  const usedGames = createMemo(() => {
    const ids = [...new Set(visibleEntries().map((e) => e.deck.game))];
    return ids.map((id) => GAMES[id] || { id, name: id });
  });

  const filtered = createMemo(() => {
    const q = query().trim().toLowerCase();
    const gf = gameFilter();
    return visibleEntries().filter((entry) => {
      if (gf && entry.deck.game !== gf) return false;
      if (q) {
        const name = String(entry.deck.name || '').toLowerCase();
        const gameName = String(GAMES[entry.deck.game]?.name || entry.deck.game).toLowerCase();
        if (!name.includes(q) && !gameName.includes(q)) return false;
      }
      return true;
    });
  });

  const ownedCounts = createMemo(() => getDeckOwnedCounts(preview()));

  function startGame(gameId) {
    navigate(deckHref(`/mypokoin/decks/new?game=${encodeURIComponent(gameId)}`, preview()));
  }

  function copyDeck(deck) {
    const copy = createDeckForGame(deck.game, {
      name: `${deck.name || 'Deck'} copy`.slice(0, 60),
      format: deck.format,
      items: (deck.items || []).map((i) => ({ ...i })),
      preview: preview(),
    });
    navigate(deckHref(`/mypokoin/decks/${copy.id}`, preview()));
  }

  function scheduleDelete(deck) {
    if (pendingDelete()) {
      window.clearTimeout(deleteTimer);
      void store.deleteDeck(pendingDelete().deck.id);
    }
    setPendingDelete({ deck });
    deleteTimer = window.setTimeout(() => {
      const target = pendingDelete();
      setPendingDelete(null);
      if (target) void store.deleteDeck(target.deck.id);
    }, UNDO_DELETE_MS);
  }

  function undoDelete() {
    window.clearTimeout(deleteTimer);
    setPendingDelete(null);
  }

  function handleImport({ game: gid, items, name }) {
    const created = createDeckForGame(gid, {
      name: name || 'Imported deck',
      items,
      preview: preview(),
    });
    navigate(deckHref(`/mypokoin/decks/${created.id}`, preview()));
  }

  const statusText = () => saveStatusLabel({
    signedIn: state().signedIn,
    status: state().status,
    storage: state().storage,
    offline: state().offline,
  });

  return (
    <div class="dk-my-wrap" id="collection-panel-decks" role="tabpanel" aria-labelledby="collection-tab-decks">
      <Show when={preview()}>
        <p class="seller-preview-banner" role="status">{DECK_PREVIEW_BANNER}</p>
      </Show>

      <div class="dk-my-bar">
        <span class="dk-status-pill">{statusText()}</span>
        <div class="dk-my-actions">
          <button type="button" class="btn ghost dk-btn-sm" onClick={() => setImportOpen(true)}>
            <ImportIcon size={15} />
            <span>Import</span>
          </button>
          <a class="btn dk-btn-sm" href={deckHref('/mypokoin/decks/new', preview())}>
            <PlusIcon size={15} />
            <span>New deck</span>
          </a>
        </div>
      </div>

      <Show when={visibleEntries().length > 0} fallback={(
        <section class="dk-empty-state">
          <h2>Start your first deck</h2>
          <GameStrip
            class="dk-game-strip"
            ariaLabel="Choose a game"
            onSelect={startGame}
            onAll={() => setShowAllGames((v) => !v)}
          />
          <Show when={showAllGames()}>
            <div class="dk-all-games">
              <For each={Object.values(GAMES)}>
                {(g) => (
                  <button
                    type="button"
                    class="dk-game-chip"
                    style={gameThemeStyle(g)}
                    onClick={() => startGame(g.id)}
                  >
                    <GameIcon game={g} />
                    <span>{g.name}</span>
                  </button>
                )}
              </For>
            </div>
          </Show>
          <button type="button" class="btn ghost" onClick={() => setImportOpen(true)}>
            <ImportIcon size={15} />
            <span>Import list</span>
          </button>
        </section>
      )}>
        <Show when={showFilters()}>
          <div class="dk-filter-bar">
            <label class="dk-search-field">
              <SearchIcon size={16} />
              <input
                type="search"
                placeholder="Search decks"
                aria-label="Search decks"
                value={query()}
                onInput={(e) => setQuery(e.currentTarget.value)}
              />
            </label>
            <div class="dk-game-filter-row" role="group" aria-label="Filter by game">
              <button
                type="button"
                class={['dk-mini-chip', { on: !gameFilter() }]}
                onClick={() => setGameFilter('')}
              >
                All
              </button>
              <For each={usedGames()}>
                {(g) => (
                  <button
                    type="button"
                    class={['dk-mini-chip', { on: gameFilter() === g.id }]}
                    style={gameThemeStyle(g)}
                    onClick={() => setGameFilter(gameFilter() === g.id ? '' : g.id)}
                  >
                    <GameIcon game={g} />
                    <span>{g.name}</span>
                  </button>
                )}
              </For>
            </div>
          </div>
        </Show>

        <div class="dk-grid">
          <a class="dk-tile dk-tile-new" href={deckHref('/mypokoin/decks/new', preview())}>
            <span class="dk-tile-new-icon"><PlusIcon size={28} /></span>
            <strong>New deck</strong>
          </a>

          <For each={filtered()} fallback={<div class="dk-no-match">No matching decks</div>}>
            {(entry) => {
              const deck = () => entry.deck;
              const idx = () => indices()[deck().game] || null;
              const fmt = () => getFormatRules(deck().game, deck().format);
              const issues = () => checkDeck(deck(), idx());
              const progress = () => primarySectionProgress(deck(), fmt());
              const own = () => deckOwnership(deck(), idx(), ownedCounts());
              const totalPkn = () => (deck().items || []).reduce((sum, item) => {
                if (String(item.section || '').toLowerCase() === 'bench') return sum;
                const unit = Number(prices()[String(item.cardId)]) || 0;
                return sum + unit * (Number(item.qty) || 0);
              }, 0);
              const targetHref = () => deckHref(`/mypokoin/decks/${deck().id}`, preview());

              return (
                <DeckTile
                  deck={deck()}
                  href={targetHref()}
                  fan={deckFanImages(deck(), idx())}
                  ruleState={ruleStateOf(issues())}
                  countLabel={progress().target > 0 ? progress().label : `${countDeckCards(deck())} cards`}
                  ownedLabel={own().needed > 0 && own().exact + own().other > 0 ? ownedShareLabel(own()) : ''}
                  pricePkn={totalPkn()}
                  onOpen={() => navigate(targetHref())}
                  onCopy={() => copyDeck(deck())}
                  onShare={() => setShareTarget(deck())}
                  onDelete={() => scheduleDelete(deck())}
                />
              );
            }}
          </For>
        </div>
      </Show>

      <Show when={pendingDelete()}>
        {(item) => (
          <div class="dk-toast" role="status">
            <span>Deleted {item().deck.name || 'deck'}</span>
            <button type="button" class="dk-toast-undo" onClick={undoDelete}>
              <UndoIcon size={14} />
              <span>Undo</span>
            </button>
          </div>
        )}
      </Show>

      <DeckTextModal
        open={importOpen()}
        initialMode="import"
        allowGameSwitch
        gameId={gameSwitcherGames()[0]?.id || 'one_piece'}
        indexForGame={(gid) => loadDeckIndex(gid, { preview: preview() })}
        onImport={handleImport}
        onClose={() => setImportOpen(false)}
      />

      <DeckShareModal
        open={Boolean(shareTarget())}
        deck={shareTarget()}
        preview={preview()}
        onToggle={async (shared) => {
          const target = shareTarget();
          if (!target) return;
          const updated = await store.shareDeck(target.id, shared);
          if (updated) setShareTarget(updated);
        }}
        onClose={() => setShareTarget(null)}
      />
    </div>
  );
}

export default function MyDecksPage() {
  return (
    <div class="page desk dk-page">
      <MyDecksPanel />
    </div>
  );
}
