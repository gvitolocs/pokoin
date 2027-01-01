import { createEffect, createMemo, createSignal, For, onCleanup, onSettled, Show } from 'solid-js';
import { useLocation, useParams } from '@solidjs/router';
import { checkDeck, getFormatRules, getGameRules, nextStep, sectionFor } from '@market/decks/deck-rules.js';
import { deckOwnership } from '@market/decks/deck-owned.js';
import { allocateDeckOffers } from '@market/decklist-commerce.js';
import { cartItemFromOffer } from '@market/cart-rows.js';
import { GAMES } from '@market/game.js';
import { gameThemeStyle } from '@market/game-themes.js';
import { readGridZoom, writeGridZoom } from '@market/grid-zoom.js';
import '@market/decks.css';
import { GameIcon } from '../../components/SearchToggles.jsx';
import GridZoomControl from '../../components/GridZoomControl.jsx';
import VirtualCardGrid from '../../components/decks/VirtualCardGrid.jsx';
import DeckPanel from '../../components/decks/DeckPanel.jsx';
import DeckSheet from '../../components/decks/DeckSheet.jsx';
import DeckTextModal from '../../components/decks/DeckTextModal.jsx';
import DeckShareModal from '../../components/decks/DeckShareModal.jsx';
import DeckCardModal from '../../components/decks/DeckCardModal.jsx';
import DeckMoney from '../../components/decks/DeckMoney.jsx';
import {
  addCardToItems,
  copyLimitForCard,
  deckQtyForKey,
  labelize,
  moveGridIndex,
  moveItemSection,
  primarySectionProgress,
  removeCardFromItems,
  ruleStateOf,
  saveStatusLabel,
  sectionCount,
  setItemPrinting,
} from '../../components/decks/deck-format.js';
import {
  AlertCircleIcon,
  CheckCircleIcon,
  ChevronLeftIcon,
  InfoCircleIcon,
  RedoIcon,
  SearchIcon,
  UndoIcon,
} from '../../components/decks/DeckIcons.jsx';
import { addCartItem } from '../../stores/cart.js';
import { DECK_PREVIEW_BANNER } from './preview.js';
import {
  deckHref,
  fetchDeckCardListings,
  fetchDeckPrices,
  getDeckOwnedCounts,
  isDeckPreview,
  loadDeckIndex,
  useDeckStore,
} from './deck-runtime.js';

const LEAD_SECTIONS = new Set(['leader', 'legend', 'hero']);

/** /mypokoin/decks/:deckId — responsive two-column builder on desktop, bottom bar + draggable sheet on phone. */
export default function DeckBuilder() {
  const params = useParams();
  const location = useLocation();
  const preview = () => isDeckPreview(location.search);
  const { store, state, dispose } = useDeckStore(preview());

  let searchInput;
  const [index, setIndex] = createSignal(null);
  const [indexLoading, setIndexLoading] = createSignal(true);
  const [indexError, setIndexError] = createSignal('');
  const [priceMap, setPriceMap] = createSignal({});
  const [query, setQuery] = createSignal('');
  const [activeSection, setActiveSection] = createSignal('');
  const [kindFilter, setKindFilter] = createSignal('');
  const [colourFilter, setColourFilter] = createSignal([]);
  const [costFilter, setCostFilter] = createSignal('');
  const [ownedOnly, setOwnedOnly] = createSignal(false);
  const [sortBy, setSortBy] = createSignal('name');
  const [gridZoom, setGridZoom] = createSignal(readGridZoom());
  const [gridCols, setGridCols] = createSignal(4);
  const [activeCardIdx, setActiveCardIdx] = createSignal(-1);
  const [sheetOpen, setSheetOpen] = createSignal(false);
  const [textModalMode, setTextModalMode] = createSignal('');
  const [shareOpen, setShareOpen] = createSignal(false);
  const [inspected, setInspected] = createSignal(null);
  const [buying, setBuying] = createSignal(false);
  const [buyReport, setBuyReport] = createSignal(null);
  const [kbOffset, setKbOffset] = createSignal(0);

  onCleanup(dispose);

  // Keep phone bottom bar above virtual keyboard using visualViewport.
  onSettled(() => {
    const vv = window.visualViewport;
    if (!vv) return undefined;
    const syncVv = () => {
      const hidden = Math.max(0, Math.round(window.innerHeight - vv.height - vv.offsetTop));
      setKbOffset(hidden > 40 ? hidden : 0);
    };
    vv.addEventListener('resize', syncVv);
    vv.addEventListener('scroll', syncVv);
    return () => {
      vv.removeEventListener('resize', syncVv);
      vv.removeEventListener('scroll', syncVv);
    };
  });

  // Select active deck whenever route param changes. Selecting writes the store
  // snapshot this effect reads, so it must no-op once that deck is the active one.
  createEffect(() => [params.deckId, state().activeId, state().decks.length], () => {
    const id = params.deckId;
    if (!id) return;
    const active = state().activeDeck;
    if (active && (state().activeId === id || active.id === id)) return;
    const found = store.selectDeck(id);
    if (!found && !preview() && state().signedIn) {
      void store.syncOnSignIn(state().uid);
    }
  });

  const deck = createMemo(() => {
    const active = state().activeDeck;
    if (active && (active.id === params.deckId || state().activeId === params.deckId)) return active;
    const match = (state().decks || []).find((d) => d.localId === params.deckId || d.serverId === params.deckId || d.deck?.id === params.deckId);
    return match?.deck || null;
  });

  const gameMeta = createMemo(() => {
    const id = deck()?.game || 'pokemon';
    return GAMES[id] || { id, name: id };
  });

  const gameRules = createMemo(() => getGameRules(deck()?.game));
  const format = createMemo(() => getFormatRules(deck()?.game, deck()?.format));

  createEffect(() => deck()?.name, (name) => {
    document.title = `${name || 'Deck builder'} · Pokoin`;
  });

  // Load card catalog once per game.
  createEffect(() => deck()?.game, (gid) => {
    if (!gid) return undefined;
    let cancelled = false;
    setIndexLoading(true);
    setIndexError('');
    setColourFilter([]);
    setKindFilter('');
    setCostFilter('');
    setActiveSection('');
    loadDeckIndex(gid, {
      preview: preview(),
      onUpdate: (nextIdx) => { if (!cancelled) setIndex(nextIdx); },
    })
      .then((idx) => {
        if (!cancelled) {
          setIndex(idx);
          setIndexLoading(false);
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setIndexError(err?.message || 'Could not load cards');
          setIndexLoading(false);
        }
      });
    return () => { cancelled = true; };
  });

  // Batch fetch cheapest live prices for cards inside the deck.
  createEffect(
    () => (deck()?.items || []).map((i) => String(i.cardId || '')).filter(Boolean).sort().join(','),
    (key) => {
      if (!key) return undefined;
      let cancelled = false;
      const ids = key.split(',');
      fetchDeckPrices(ids, deck()?.game || 'pokemon', preview())
        .then((map) => { if (!cancelled && map) setPriceMap((prev) => ({ ...prev, ...map })); })
        .catch(() => {});
      return () => { cancelled = true; };
    },
  );

  const ownedCounts = createMemo(() => getDeckOwnedCounts(preview()));
  const issues = createMemo(() => (deck() ? checkDeck(deck(), index()) : []));
  const stepText = createMemo(() => (deck() ? nextStep(deck(), index()) : ''));
  const ruleState = createMemo(() => ruleStateOf(issues()));
  const progress = createMemo(() => primarySectionProgress(deck(), format()));

  const ownership = createMemo(() => {
    if (!deck()) return { needed: 0, exact: 0, other: 0, missing: 0, lines: [], missingItems: [] };
    return deckOwnership(deck(), index(), ownedCounts());
  });

  const ownedByLine = createMemo(() => {
    const map = new Map();
    for (const line of ownership().lines || []) {
      map.set(`${line.item.section}::${line.item.key}`, line);
    }
    return map;
  });

  const totalPkn = createMemo(() => {
    const d = deck();
    if (!d) return 0;
    const pm = priceMap();
    return (d.items || []).reduce((sum, item) => {
      if (String(item.section || '').toLowerCase() === 'bench') return sum;
      const unit = Number(pm[String(item.cardId)]) || 0;
      return sum + unit * (Number(item.qty) || 0);
    }, 0);
  });

  const filteredCards = createMemo(() => {
    const idx = index();
    if (!idx) return [];
    const colours = colourFilter();
    const filters = {
      kinds: kindFilter() ? [kindFilter()] : null,
      colours: colours.length ? colours : null,
      colorMode: colours.length ? 'within' : 'any',
      cost: costFilter() ? [costFilter()] : null,
      section: activeSection() || '',
      line: format().line || '',
      format: format(),
      owned: ownedOnly() ? ownedCounts() : null,
    };
    return idx.search(query(), filters, sortBy());
  });

  function updateCurrentDeck(patchFn) {
    const d = deck();
    if (!d) return;
    store.updateDeck(d.id, patchFn);
  }

  function addCard(card, explicitSection = '') {
    const d = deck();
    if (!d || !card) return;
    const targetSec = explicitSection || sectionFor(card, format(), d);
    updateCurrentDeck((cur) => ({
      ...cur,
      items: addCardToItems(cur.items, card, targetSec, 1),
    }));

    // RULES.md flow #2: picking leader / legend / hero sets colour filter and jumps to main.
    if (!explicitSection && LEAD_SECTIONS.has(String(targetSec).toLowerCase())) {
      const cols = Array.isArray(card.colors) ? card.colors.filter(Boolean) : [];
      if (cols.length) setColourFilter(cols);
      const hasMain = (format().sections || []).some((s) => s.key === 'main');
      if (hasMain) setActiveSection('main');
    }
  }

  function removeCard(card, section = '') {
    if (!card) return;
    updateCurrentDeck((cur) => ({
      ...cur,
      items: removeCardFromItems(cur.items, card.key, section, 1),
    }));
  }

  function moveSection(key, fromSec, toSec) {
    updateCurrentDeck((cur) => ({
      ...cur,
      items: moveItemSection(cur.items, key, fromSec, toSec),
    }));
  }

  function pickPrinting(card, printing) {
    const target = inspected();
    const sec = target?.item?.section || sectionFor(card, format(), deck());
    updateCurrentDeck((cur) => ({
      ...cur,
      items: setItemPrinting(cur.items, card.key, sec, printing),
    }));
    const newId = Array.isArray(printing) ? String(printing[0] || '') : String(printing?.cardId || '');
    setInspected((prev) => (prev ? { ...prev, selectedCardId: newId } : null));
  }

  function toggleColour(color) {
    setColourFilter((prev) => (prev.includes(color) ? prev.filter((c) => c !== color) : [...prev, color]));
  }

  async function buyMissing() {
    if (buying()) return;
    const targets = ownership().missingItems;
    const linked = targets.filter((i) => /^\d+$/.test(String(i.cardId || '')));
    if (!linked.length) return;

    setBuying(true);
    setBuyReport(null);
    try {
      const needById = new Map();
      const itemById = new Map();
      for (const item of linked) {
        const cid = String(item.cardId);
        needById.set(cid, (needById.get(cid) || 0) + (Number(item.qty) || 0));
        if (!itemById.has(cid)) itemById.set(cid, item);
      }

      const missing = [];
      let added = 0;
      const entries = [...needById.entries()];
      await Promise.all(entries.map(async ([cid, needQty]) => {
        const listings = await fetchDeckCardListings(cid, preview());
        const plan = allocateDeckOffers(needQty, listings);
        const item = itemById.get(cid);
        const shaped = { id: cid, name: item.name, imageUrl: item.image || '' };
        for (const alloc of plan.allocations) {
          addCartItem({ ...cartItemFromOffer(shaped, alloc.offer), qty: alloc.qty });
          added += alloc.qty;
        }
        if (plan.missingQty > 0) {
          missing.push({ name: item.name, qty: plan.missingQty });
        }
      }));

      setBuyReport({
        added,
        missing,
        summary: added > 0
          ? `Added ${added} to cart${missing.length ? `, ${missing.reduce((s, m) => s + m.qty, 0)} unavailable` : ''}`
          : 'No live listings found',
      });
    } finally {
      setBuying(false);
    }
  }

  // Desktop keyboard shortcuts: /, arrows, Enter, Shift+Enter, Ctrl+Z / Ctrl+Shift+Z.
  onSettled(() => {
    const onKeyDown = (event) => {
      const tag = String(event.target?.tagName || '').toLowerCase();
      const inField = tag === 'input' || tag === 'textarea' || tag === 'select' || event.target?.isContentEditable;

      if ((event.ctrlKey || event.metaKey) && !inField) {
        const k = event.key.toLowerCase();
        if (k === 'z' && !event.shiftKey) {
          event.preventDefault();
          store.undo(deck()?.id);
          return;
        }
        if ((k === 'z' && event.shiftKey) || k === 'y') {
          event.preventDefault();
          store.redo(deck()?.id);
          return;
        }
      }

      if (inField) {
        if (event.key === 'Escape' && event.target === searchInput) {
          searchInput.blur();
        }
        return;
      }

      if (textModalMode() || shareOpen() || inspected() || sheetOpen()) return;

      if (event.key === '/') {
        // The header search binds "/" on document in capture; take it first on this page.
        event.preventDefault();
        event.stopPropagation();
        searchInput?.focus();
        searchInput?.select();
        return;
      }

      const list = filteredCards();
      if (['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(event.key) && list.length) {
        event.preventDefault();
        setActiveCardIdx((cur) => moveGridIndex(cur, event.key, gridCols(), list.length));
        return;
      }

      if (event.key === 'Enter' && activeCardIdx() >= 0 && list[activeCardIdx()]) {
        event.preventDefault();
        const card = list[activeCardIdx()];
        if (event.shiftKey) removeCard(card);
        else addCard(card);
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  });

  const saveLabel = () => saveStatusLabel({
    signedIn: state().signedIn,
    status: state().status,
    storage: state().storage,
    offline: state().offline,
  });

  const sectionTabs = () => {
    const base = Array.isArray(format()?.sections) ? format().sections : [];
    return base;
  };

  function panelProps() {
    return {
      deck: deck(),
      format: format(),
      index: index(),
      issues: issues(),
      priceMap: priceMap(),
      totalPkn: totalPkn(),
      owned: ownership(),
      ownedByLine: ownedByLine(),
      buying: buying(),
      buyCount: ownership().needed > 0 ? ownership().missingItems.length : 0,
      missingCount: ownership().missing,
      buyReport: buyReport(),
      onInc: (item) => addCard(index()?.byKey?.get(item.key) || item, item.section),
      onDec: (item) => removeCard(item, item.section),
      onMove: moveSection,
      onInspect: (card, item) => setInspected({ card, item, selectedCardId: item?.cardId || card?.cardId }),
      onImport: () => setTextModalMode('import'),
      onExport: () => setTextModalMode('export'),
      onShare: () => setShareOpen(true),
      onBuyMissing: buyMissing,
    };
  }

  return (
    <Show when={deck()} fallback={(
      <div class="page desk dk-page dk-not-found">
        <h1>Deck not found</h1>
        <a class="btn" href={deckHref('/mypokoin/collection/decks', preview())}>Back to My decks</a>
      </div>
    )}>
      {(d) => (
        <div
          class="dk-builder"
          style={{
            ...gameThemeStyle(gameMeta()),
            '--dk-kb-offset': `${kbOffset()}px`,
          }}
        >
          <Show when={preview()}>
            <p class="seller-preview-banner dk-builder-banner" role="status">{DECK_PREVIEW_BANNER}</p>
          </Show>

          <header class="dk-builder-head">
            <a
              class="dk-icon-btn dk-back-btn"
              href={deckHref('/mypokoin/collection/decks', preview())}
              aria-label="Back to My decks"
            >
              <ChevronLeftIcon size={20} />
            </a>

            <span class="dk-head-game" title={gameMeta().name}>
              <GameIcon game={gameMeta()} />
            </span>

            <input
              type="text"
              class="dk-name-input"
              aria-label="Deck name"
              maxLength={60}
              value={d().name}
              onInput={(e) => updateCurrentDeck((cur) => ({ ...cur, name: e.currentTarget.value }))}
            />

            <Show when={(gameRules().formats || []).length > 1}>
              <select
                class="dk-format-select"
                aria-label="Format"
                value={d().format || format().id}
                onChange={(e) => updateCurrentDeck((cur) => ({ ...cur, format: e.currentTarget.value }))}
              >
                <For each={gameRules().formats}>
                  {(fmt) => <option value={fmt.id} selected={fmt.id === (d().format || format().id)}>{fmt.name}</option>}
                </For>
              </select>
            </Show>

            <span class="dk-save-pill" role="status">{saveLabel()}</span>

            <div class="dk-head-undo">
              <button
                type="button"
                class="dk-icon-btn"
                aria-label="Undo"
                disabled={!state().canUndo}
                onClick={() => store.undo(d().id)}
              >
                <UndoIcon size={17} />
              </button>
              <button
                type="button"
                class="dk-icon-btn"
                aria-label="Redo"
                disabled={!state().canRedo}
                onClick={() => store.redo(d().id)}
              >
                <RedoIcon size={17} />
              </button>
            </div>
          </header>

          <Show when={state().activeConflict}>
            <div class="dk-conflict-bar" role="alert">
              <span>Changed elsewhere</span>
              <div>
                <button type="button" class="btn ghost dk-btn-sm" onClick={() => store.resolveConflict(d().id, 'take_saved')}>
                  Take saved
                </button>
                <button type="button" class="btn dk-btn-sm" onClick={() => store.resolveConflict(d().id, 'keep_mine')}>
                  Keep mine
                </button>
              </div>
            </div>
          </Show>

          <div class="dk-builder-body">
            <section class="dk-browser" aria-label="Card browser">
              <div class="dk-browser-tools">
                <div class="dk-section-tabs" role="tablist" aria-label="Section filter">
                  <button
                    type="button"
                    role="tab"
                    aria-selected={String(!activeSection())}
                    class={['dk-sec-tab', { on: !activeSection() }]}
                    onClick={() => setActiveSection('')}
                  >
                    All
                  </button>
                  <For each={sectionTabs()}>
                    {(sec) => {
                      const c = () => sectionCount(d(), sec.key);
                      const label = () => (sec.min === sec.max && sec.max ? `${c()}/${sec.max}` : String(c()));
                      return (
                        <button
                          type="button"
                          role="tab"
                          aria-selected={String(activeSection() === sec.key)}
                          class={['dk-sec-tab', { on: activeSection() === sec.key }]}
                          onClick={() => setActiveSection(activeSection() === sec.key ? '' : sec.key)}
                        >
                          <span>{sec.label}</span>
                          <em>{label()}</em>
                        </button>
                      );
                    }}
                  </For>
                </div>

                <div class="dk-search-row">
                  <label class="dk-search-field">
                    <SearchIcon size={16} />
                    <input
                      ref={(node) => { searchInput = node; }}
                      type="search"
                      placeholder="Search cards  /"
                      aria-label="Search cards"
                      value={query()}
                      onInput={(e) => { setQuery(e.currentTarget.value); setActiveCardIdx(-1); }}
                    />
                  </label>
                  <select class="dk-sort-select" aria-label="Sort" value={sortBy()} onChange={(e) => setSortBy(e.currentTarget.value)}>
                    <option value="name">Name</option>
                    <option value="cost">Cost ↑</option>
                    <option value="cost-desc">Cost ↓</option>
                    <option value="number">Number</option>
                  </select>
                  <GridZoomControl class="dk-zoom" value={gridZoom()} onChange={(v) => setGridZoom(writeGridZoom(v))} />
                </div>

                <div class="dk-chip-row">
                  <For each={index()?.facets?.colours || []}>
                    {(col) => (
                      <button
                        type="button"
                        class={['dk-mini-chip', { on: colourFilter().includes(col) }]}
                        aria-pressed={String(colourFilter().includes(col))}
                        onClick={() => toggleColour(col)}
                      >
                        {labelize(col)}
                      </button>
                    )}
                  </For>
                  <Show when={(index()?.facets?.kinds || []).length > 0}>
                    <select class="dk-filter-select" aria-label="Kind" value={kindFilter()} onChange={(e) => setKindFilter(e.currentTarget.value)}>
                      <option value="">Kind</option>
                      <For each={index().facets.kinds}>
                        {(k) => <option value={k}>{labelize(k)}</option>}
                      </For>
                    </select>
                  </Show>
                  <select class="dk-filter-select" aria-label="Cost" value={costFilter()} onChange={(e) => setCostFilter(e.currentTarget.value)}>
                    <option value="">Cost</option>
                    <For each={['0', '1', '2', '3', '4', '5', '6', '7+']}>
                      {(c) => <option value={c}>{c}</option>}
                    </For>
                  </select>
                  <button
                    type="button"
                    class={['dk-mini-chip', { on: ownedOnly() }]}
                    aria-pressed={String(ownedOnly())}
                    onClick={() => setOwnedOnly((v) => !v)}
                  >
                    Owned
                  </button>
                  <span class="dk-result-count">{filteredCards().length}</span>
                </div>
              </div>

              <Show
                when={!indexLoading() && !indexError() && !index()?.noFacts}
                fallback={(
                  <div class="dk-browser-state dk-no-facts">
                    <span>{indexError() ? 'No card list yet' : (index()?.noFacts ? 'No card list for this game yet' : 'Loading cards…')}</span>
                    <Show when={indexError() || index()?.noFacts}>
                      <button type="button" class="btn ghost dk-btn-sm" onClick={() => setTextModalMode('import')}>
                        Import list
                      </button>
                    </Show>
                  </div>
                )}
              >
                <VirtualCardGrid
                  cards={filteredCards()}
                  zoom={gridZoom()}
                  activeIndex={activeCardIdx()}
                  onColumns={setGridCols}
                  onFocusIndex={setActiveCardIdx}
                  qtyOf={(card) => deckQtyForKey(d(), card.key)}
                  limitOf={(card) => copyLimitForCard(card, format())}
                  ownedOf={(card) => ownedCounts().get(String(card.cardId)) || 0}
                  onAdd={(card) => addCard(card)}
                  onRemove={(card) => removeCard(card)}
                  onInspect={(card) => setInspected({ card, selectedCardId: card.cardId })}
                />
              </Show>
            </section>

            <aside class="dk-side" aria-label="Deck">
              <DeckPanel {...panelProps()} />
            </aside>
          </div>

          <div class="dk-phone-bar" role="region" aria-label="Deck summary">
            <button type="button" class="dk-phone-open" onClick={() => setSheetOpen(true)}>
              <span class="dk-phone-count">{progress().label}</span>
              <span class={['dk-rule-dot', `is-${ruleState()}`]}>
                <Show
                  when={ruleState() === 'ok'}
                  fallback={ruleState() === 'error' ? <AlertCircleIcon size={15} /> : <InfoCircleIcon size={15} />}
                >
                  <CheckCircleIcon size={15} />
                </Show>
              </span>
              <span class="dk-phone-step">{stepText()}</span>
              <Show when={totalPkn() > 0}>
                <DeckMoney pkn={totalPkn()} compact class="dk-phone-price" />
              </Show>
            </button>

            <div class="dk-phone-actions">
              <button
                type="button"
                class="dk-icon-btn"
                aria-label="Undo"
                disabled={!state().canUndo}
                onClick={() => store.undo(d().id)}
              >
                <UndoIcon size={18} />
              </button>
              <button
                type="button"
                class="dk-icon-btn"
                aria-label="Redo"
                disabled={!state().canRedo}
                onClick={() => store.redo(d().id)}
              >
                <RedoIcon size={18} />
              </button>
            </div>
          </div>

          <DeckSheet open={sheetOpen()} title={`${d().name || 'Deck'} · ${progress().label}`} onClose={() => setSheetOpen(false)}>
            <DeckPanel {...panelProps()} />
          </DeckSheet>

          <DeckTextModal
            open={Boolean(textModalMode())}
            initialMode={textModalMode() || 'import'}
            gameId={d().game}
            deck={d()}
            index={index()}
            onImport={({ items }) => {
              updateCurrentDeck((cur) => ({ ...cur, items }));
            }}
            onClose={() => setTextModalMode('')}
          />

          <DeckShareModal
            open={shareOpen()}
            deck={d()}
            preview={preview()}
            onToggle={(shared) => store.shareDeck(d().id, shared)}
            onClose={() => setShareOpen(false)}
          />

          <DeckCardModal
            card={inspected()?.card}
            selectedCardId={inspected()?.selectedCardId}
            qty={inspected()?.card ? deckQtyForKey(d(), inspected().card.key) : 0}
            pricePkn={inspected()?.card ? (Number(priceMap()[String(inspected().card.cardId)]) || 0) : 0}
            preview={preview()}
            onAdd={(card) => addCard(card)}
            onRemove={(card) => removeCard(card)}
            onBench={(card) => addCard(card, 'bench')}
            onPickPrinting={pickPrinting}
            onClose={() => setInspected(null)}
          />
        </div>
      )}
    </Show>
  );
}
