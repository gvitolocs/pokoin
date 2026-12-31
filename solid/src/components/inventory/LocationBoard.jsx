import { createMemo, createSignal, For, Show } from 'solid-js';
import {
  boxPositionBuckets,
  filterBoxStacks,
  groupBoxStacks,
  inventoryListingHref,
  listingBox,
} from '@market/inventory-listings.js';
import { GAMES } from '@market/game.js';
import { conditionChipSrc, conditionShort, conditionTone, listingLanguageFlag } from '@market/listing-meta.js';
import { memoizePair } from '../../lib/derived-cache.js';
import { COLLECTION_BATCH_SIZE, nextCollectionBatch } from './collection-batch.js';
import { imageSrc } from '@market/api.js';
import { gridZoomStyle, readGridZoom, writeGridZoom } from '@market/grid-zoom.js';
import RowThumb from './RowThumb.jsx';
import ScanImage from '../ScanImage.jsx';
import GridZoomControl from '../GridZoomControl.jsx';
import { createViewMorph } from '../../lib/view-morph.js';

function stackLabel(stack) {
  return stack === 0 ? 'Cards in the box' : `Stack ${stack}`;
}

function gameLabel(id) {
  const key = String(id || 'pokemon').trim().toLowerCase();
  return GAMES[key]?.shortName || GAMES[key]?.name || key;
}

const paused = (row) => String(row?.status || '').toLowerCase() === 'paused';

const stacksOf = memoizePair(groupBoxStacks);

/**
 * One box: every listing stored in it across all TCGs, grouped per divider
 * stack, then position, then listed date, with instant position jump and search.
 */
export default function LocationBoard(props) {
  // The URL may carry a full slot string (…/location/megaevoluzionietb·2-4) —
  // the box is the part before the first separator.
  const box = () => listingBox(props.location) || props.location;
  // Six places below read the grouping; without the memo that is six walks of
  // the box, and a tab switch repeats them over an unchanged book.
  const allStacks = createMemo(() => stacksOf(props.rows, box()));
  const [posInput, setPosInput] = createSignal('');
  const [selectedRange, setSelectedRange] = createSignal(null);
  const [query, setQuery] = createSignal('');
  const [selectedGame, setSelectedGame] = createSignal('');
  const [viewMode, setViewMode] = createSignal((() => {
    try { return localStorage.getItem('pokoin.locView') === 'grid' ? 'grid' : 'list'; } catch (_) { return 'list'; }
  })());
  const morph = createViewMorph();
  const chooseViewMode = (next) => {
    morph.turn(() => setViewMode(next));
    try { localStorage.setItem('pokoin.locView', next); } catch (_) { /* private mode */ }
  };
  const [gridZoom, setGridZoom] = createSignal(readGridZoom());
  const chooseGridZoom = (next) => setGridZoom(writeGridZoom(next));
  // Distinct games stored in this physical box (only show filter pills when >1 TCG).
  const boxGames = createMemo(() => {
    const counts = new Map();
    for (const stack of allStacks()) {
      for (const row of stack.postings) {
        const g = String(row?.marketplaceGame || row?.marketplace_game || 'pokemon').trim().toLowerCase();
        counts.set(g, (counts.get(g) || 0) + 1);
      }
    }
    return [...counts.entries()]
      .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
      .map(([id, count]) => ({ id, count, label: gameLabel(id) }));
  });
  const isMultiGame = () => boxGames().length > 1;
  const parsedPos = createMemo(() => {
    const n = Number.parseInt(posInput().trim(), 10);
    return Number.isFinite(n) && n > 0 ? n : null;
  });
  const gameScopedStacks = createMemo(() => (
    selectedGame() ? filterBoxStacks(allStacks(), { game: selectedGame() }) : allStacks()
  ));
  const buckets = createMemo(() => boxPositionBuckets(gameScopedStacks(), { maxChips: 24 }));
  const stacks = createMemo(() => filterBoxStacks(allStacks(), {
    position: parsedPos(),
    range: parsedPos() == null ? selectedRange() : null,
    query: query(),
    game: selectedGame(),
  }));
  const hasFilter = () => Boolean(parsedPos() != null || selectedRange() || query().trim() || selectedGame());
  const clearFilters = () => {
    setPosInput('');
    setSelectedRange(null);
    setQuery('');
    setSelectedGame('');
  };
  // A box can hold thousands of slots, so each stack paints 40 postings at a
  // time; the limit is per stack because a tall stack has nothing to do with
  // the neighbour below it.
  const [limits, setLimits] = createSignal({});
  const limitOf = (stack) => limits()[stack.stack] ?? COLLECTION_BATCH_SIZE;
  const shownPostings = (stack) => stack.postings.slice(0, limitOf(stack));
  const setLimit = (stack, value) => setLimits((prev) => ({ ...prev, [stack.stack]: value }));
  const dividerCount = () => stacks().filter((stack) => stack.stack > 0).length;
  const postings = () => stacks().reduce((sum, stack) => sum + stack.postingCount, 0);
  const copies = () => stacks().reduce((sum, stack) => sum + stack.copies, 0);
  const totalPostings = () => allStacks().reduce((sum, stack) => sum + stack.postingCount, 0);

  return (
    <section class="inv-board" aria-label={`Cards in ${box()}`} ref={morph.ref}>
      <div class="mypokoin-panel-head">
        <div>
          <h2>{box()}</h2>
          <p class="mypokoin-help">
            Listings stored in this box, by stack and position.
            <Show when={props.extraGamesLoading}>{' '}Loading other games in this box…</Show>
          </p>
        </div>
        <a class="btn" href="/inventory/scan">Scan cards</a>
      </div>
      <div class="inv-summary">
        <Show when={dividerCount() > 0}><div class="inv-stat"><strong>{dividerCount()}</strong><span>Stacks</span></div></Show>
        <div class="inv-stat"><strong>{postings()}</strong><span>{hasFilter() ? `of ${totalPostings()} postings` : 'Postings'}</span></div>
        <div class="inv-stat is-gold"><strong>{copies()}</strong><span>Copies</span></div>
      </div>

      <div class="loc-view-bar">
        <p class="loc-box-line">
          Box <strong>{box()}</strong>
          <Show when={box() !== props.location}><span class="loc-box-alt"> (opened as {props.location})</span></Show>
          <Show when={buckets().min != null && buckets().max != null}>
            <span class="loc-box-alt">
              {' · pos '}
              {buckets().min === buckets().max ? buckets().min : `${buckets().min}–${buckets().max}`}
            </span>
          </Show>
        </p>
        <div class="loc-view-tools">
          <div class="inv-layout" role="group" aria-label="Box view">
            <button type="button" class={{ on: viewMode() === 'list' }} aria-pressed={viewMode() === 'list'} onClick={() => chooseViewMode('list')}>List</button>
            <button type="button" class={{ on: viewMode() === 'grid' }} aria-pressed={viewMode() === 'grid'} onClick={() => chooseViewMode('grid')}>Grid</button>
          </div>
          <Show when={viewMode() === 'grid'}>
            <GridZoomControl value={gridZoom()} onChange={chooseGridZoom} />
          </Show>
        </div>
      </div>

      <Show when={allStacks().length > 0}>
        <div class="loc-filter-bar">
          <div class="loc-filter-inputs">
            <input
              type="text"
              inputmode="numeric"
              pattern="[0-9]*"
              class="inv-search loc-pos-jump-input"
              placeholder={buckets().min != null ? `Go to pos (${buckets().min}–${buckets().max})…` : 'Go to pos…'}
              aria-label={`Jump to position in ${box()}`}
              value={posInput()}
              onInput={(event) => {
                setPosInput(event.currentTarget.value.replace(/\D/g, '').slice(0, 5));
                setSelectedRange(null);
              }}
            />
            <input
              type="search"
              class="inv-search loc-search-input"
              placeholder="Filter card, set, or # in this box…"
              aria-label={`Filter cards in ${box()}`}
              value={query()}
              onInput={(event) => setQuery(event.currentTarget.value)}
            />
            <Show when={hasFilter()}>
              <button type="button" class="btn ghost loc-filter-clear" onClick={clearFilters}>Clear</button>
            </Show>
          </div>

          <Show when={isMultiGame()}>
            <div class="loc-game-pills" role="group" aria-label="Filter by game in this box">
              <button
                type="button"
                class={['inv-loc-stack-chip', { on: !selectedGame() }]}
                aria-pressed={String(!selectedGame())}
                onClick={() => setSelectedGame('')}
              >
                All games ({totalPostings()})
              </button>
              <For each={boxGames()}>
                {(g) => (
                  <button
                    type="button"
                    class={['inv-loc-stack-chip', { on: selectedGame() === g.id }]}
                    aria-pressed={String(selectedGame() === g.id)}
                    onClick={() => setSelectedGame((cur) => (cur === g.id ? '' : g.id))}
                  >
                    {g.label} ({g.count})
                  </button>
                )}
              </For>
            </div>
          </Show>

          <Show when={buckets().items.length > 1}>
            <div class="loc-pos-chips" role="group" aria-label={`Positions in ${box()}`}>
              <button
                type="button"
                class={['inv-loc-stack-chip', { on: parsedPos() == null && !selectedRange() }]}
                aria-pressed={String(parsedPos() == null && !selectedRange())}
                onClick={() => {
                  setPosInput('');
                  setSelectedRange(null);
                }}
              >
                All
              </button>
              <For each={buckets().items}>
                {(item) => {
                  const isActive = () => (
                    buckets().mode === 'chips'
                      ? parsedPos() === item.min
                      : Boolean(selectedRange() && selectedRange()[0] === item.min && selectedRange()[1] === item.max)
                  );
                  return (
                    <button
                      type="button"
                      class={['inv-loc-stack-chip', { on: isActive() }]}
                      aria-pressed={String(isActive())}
                      title={`Position ${item.label} (${item.count} ${item.count === 1 ? 'listing' : 'listings'})`}
                      onClick={() => {
                        if (buckets().mode === 'chips') {
                          setSelectedRange(null);
                          setPosInput((cur) => (cur === String(item.min) ? '' : String(item.min)));
                        } else {
                          setPosInput('');
                          setSelectedRange((cur) => (cur && cur[0] === item.min && cur[1] === item.max ? null : [item.min, item.max]));
                        }
                      }}
                    >
                      {item.label}
                    </button>
                  );
                }}
              </For>
            </div>
          </Show>
        </div>
      </Show>

      <Show
        when={stacks().length}
        fallback={(
          <div class="mypokoin-empty">
            <p class="inv-empty">
              {hasFilter()
                ? (parsedPos() != null
                  ? `No listing at position ${parsedPos()} in ${box()}.`
                  : `No listings match your filter in ${box()}.`)
                : 'Nothing stored in this box.'}
            </p>
            <Show when={hasFilter()} fallback={<a class="btn" href="/inventory/scan">Scan cards</a>}>
              <button type="button" class="btn ghost" onClick={clearFilters}>Show all in {box()}</button>
            </Show>
          </div>
        )}
      >
        <div class="loc-list">
          <For each={stacks()}>
            {(stack) => (
              <div class="loc-stack">
                <div class="loc-stack-title">
                  <span class="loc-stack-no">{stackLabel(stack.stack)}</span>
                  <span class="loc-count">
                    <strong>{stack.postingCount}</strong>
                    {' '}
                    {stack.postingCount === 1 ? 'posting' : 'postings'}
                    {' · '}
                    {stack.copies} {stack.copies === 1 ? 'copy' : 'copies'}
                  </span>
                </div>
                <Show
                  when={viewMode() === 'grid'}
                  fallback={(
                    <div class="loc-postings">
                      <For each={shownPostings(stack)}>
                    {(row) => {
                      const language = row?.language ? listingLanguageFlag(row.language) : null;
                      const slotPosition = row.slotPosition ? ` · pos ${row.slotPositionText || row.slotPosition}` : '';
                      const rowGame = String(row?.marketplaceGame || row?.marketplace_game || 'pokemon').trim().toLowerCase();
                      return (
                        <a class="loc-posting" href={inventoryListingHref(row)} data-morph-card="true">
                          <RowThumb row={row} morphKey={String(row?.id ?? '')} />
                          <span class="inv-card-txt" data-morph-text="true">
                            <strong>
                              {row?.cardName || row?.name || 'Listing'}
                              <Show when={isMultiGame()}>
                                <span class="loc-game-badge">{gameLabel(rowGame)}</span>
                              </Show>
                            </strong>
                            <span class="inv-card-sub">
                              {row?.setName || ''}{row?.collectorNumber ? `${row?.setName ? ' · ' : ''}#${row.collectorNumber}` : ''}
                              {slotPosition}
                            </span>
                          </span>
                          <span class="loc-stack-meta">
                            <img
                              class={`shop-cond is-${conditionTone(row.condition)}`}
                              src={conditionChipSrc(row.condition)}
                              alt={conditionShort(row.condition) || 'NM'}
                              title={conditionShort(row.condition) || 'NM'}
                              width="34"
                              height="24"
                              loading="lazy"
                            />
                            <Show when={language}><img class="inv-flag" src={language.src} alt={language.code} width="18" height="18" loading="lazy" /></Show>
                            <span class="inv-qty num">{Math.max(0, Number(row?.quantityAvailable ?? row?.quantity_available ?? 0) || 0)}×</span>
                            <span class="inv-price num">{props.formatPrice(row?.pricePkn ?? row?.price_pkn)}</span>
                            <span class={['inv-status', paused(row) ? 'is-paused' : 'is-live']}>{paused(row) ? 'Paused' : 'Live'}</span>
                          </span>
                        </a>
                      );
                    }}
                      </For>
                    </div>
                  )}
                >
                  <div class="collection-tile-grid inv-grid loc-grid" style={gridZoomStyle(gridZoom())}>
                    <For each={shownPostings(stack)}>
                      {(row) => {
                        const language = row?.language ? listingLanguageFlag(row.language) : null;
                        const slotPosition = row.slotPosition ? `pos ${row.slotPositionText || row.slotPosition}` : '';
                        const rowGame = String(row?.marketplaceGame || row?.marketplace_game || '').trim().toLowerCase() || undefined;
                        const src = imageSrc({
                          id: row?.cardId || row?.card_id,
                          imageUrl: row?.cardImageUrl || row?.card_image_url || '',
                          heroImageUrl: row?.cardImageUrl || row?.card_image_url || '',
                        }, 'hero', rowGame);
                        return (
                          <a class="collection-tile" href={inventoryListingHref(row)} draggable="false" data-morph-card="true">
                            <ScanImage class="collection-tile-art" letterClass="collection-tile-art scan-letter" src={src} label={row?.cardName || row?.name || 'Listing'} alt={row?.cardName || 'Listing'} morphKey={String(row?.id ?? '')} />
                            <span class="collection-tile-body" data-morph-text="true">
                              <strong class="thread-title">
                                {row?.cardName || row?.name || 'Listing'}
                                <Show when={isMultiGame()}>
                                  <span class="loc-game-badge">{gameLabel(rowGame || 'pokemon')}</span>
                                </Show>
                              </strong>
                              <span class="thread-meta">{[row?.setName, row?.collectorNumber ? `#${row.collectorNumber}` : '', slotPosition].filter(Boolean).join(' · ')}</span>
                              <span class="inv-tile-facets">
                                <img class={`shop-cond is-${conditionTone(row.condition)}`} src={conditionChipSrc(row.condition)} alt={conditionShort(row.condition) || 'NM'} width="32" height="22" loading="lazy" />
                                <Show when={language}><img class="inv-flag" src={language.src} alt={language.code} width="16" height="16" loading="lazy" /></Show>
                                <span class="inv-tile-qty num">×{Math.max(0, Number(row?.quantityAvailable ?? row?.quantity_available ?? 0) || 0)}</span>
                              </span>
                              <span class="inv-tile-price-row">
                                <span class="collection-tile-price">{props.formatPrice(row?.pricePkn ?? row?.price_pkn)}</span>
                                <span class={['inv-status', paused(row) ? 'is-paused' : 'is-live']}>{paused(row) ? 'Paused' : 'Live'}</span>
                              </span>
                            </span>
                          </a>
                        );
                      }}
                    </For>
                  </div>
                </Show>
                <Show when={stack.postings.length > limitOf(stack)}>
                  <button type="button" class="btn ghost" onClick={() => setLimit(stack, nextCollectionBatch(limitOf(stack), stack.postings.length))}>Show more</button>
                </Show>
              </div>
            )}
          </For>
        </div>
      </Show>
    </section>
  );
}
