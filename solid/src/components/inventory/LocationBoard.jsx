import { createMemo, createSignal, For, Show } from 'solid-js';
import { groupBoxStacks, inventoryListingHref, listingBox } from '@market/inventory-listings.js';
import { conditionChipSrc, conditionShort, conditionTone, listingLanguageFlag } from '@market/listing-meta.js';
import { memoizePair } from '../../lib/derived-cache.js';
import { COLLECTION_BATCH_SIZE, nextCollectionBatch } from './collection-batch.js';
import { imageSrc } from '@market/api.js';
import { gridZoomStyle, readGridZoom, writeGridZoom } from '@market/grid-zoom.js';
import RowThumb from './RowThumb.jsx';
import ScanImage from '../ScanImage.jsx';
import GridZoomControl from '../GridZoomControl.jsx';

function stackLabel(stack) {
  return stack === 0 ? 'Cards in the box' : `Stack ${stack}`;
}

const paused = (row) => String(row?.status || '').toLowerCase() === 'paused';

const stacksOf = memoizePair(groupBoxStacks);

/**
 * One box: every listing stored in
 * it, grouped per divider stack, then position, then listed date.
 */
export default function LocationBoard(props) {
  // The URL may carry a full slot string (…/location/megaevoluzionietb·2-4) —
  // the box is the part before the first separator.
  const box = () => listingBox(props.location) || props.location;
  // Six places below read the grouping; without the memo that is six walks of
  // the box, and a tab switch repeats them over an unchanged book.
  const stacks = createMemo(() => stacksOf(props.rows, box()));
  const [viewMode, setViewMode] = createSignal((() => {
    try { return localStorage.getItem('pokoin.locView') === 'grid' ? 'grid' : 'list'; } catch (_) { return 'list'; }
  })());
  const chooseViewMode = (next) => {
    setViewMode(next);
    try { localStorage.setItem('pokoin.locView', next); } catch (_) { /* private mode */ }
  };
  const [gridZoom, setGridZoom] = createSignal(readGridZoom());
  const chooseGridZoom = (next) => setGridZoom(writeGridZoom(next));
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

  return (
    <section class="inv-board" aria-label={`Cards in ${box()}`}>
      <div class="mypokoin-panel-head">
        <div>
          <h2>{box()}</h2>
          <p class="mypokoin-help">Listings stored in this box, by stack and position.</p>
        </div>
        <a class="btn" href="/inventory/scan">Scan cards</a>
      </div>
      <div class="inv-summary">
        <Show when={dividerCount() > 0}><div class="inv-stat"><strong>{dividerCount()}</strong><span>Stacks</span></div></Show>
        <div class="inv-stat"><strong>{postings()}</strong><span>Postings</span></div>
        <div class="inv-stat is-gold"><strong>{copies()}</strong><span>Copies</span></div>
      </div>

      <div class="loc-view-bar">
        <p class="loc-box-line">
          Box <strong>{box()}</strong>
          <Show when={box() !== props.location}><span class="loc-box-alt"> (opened as {props.location})</span></Show>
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

      <Show when={stacks().length} fallback={<div class="mypokoin-empty"><p class="inv-empty">Nothing stored in this box.</p><a class="btn" href="/inventory/scan">Scan cards</a></div>}>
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
                      return (
                        <a class="loc-posting" href={inventoryListingHref(row)}>
                          <RowThumb row={row} />
                          <span class="inv-card-txt">
                            <strong>{row?.cardName || row?.name || 'Listing'}</strong>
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
                        const src = imageSrc({
                          id: row?.cardId || row?.card_id,
                          imageUrl: row?.cardImageUrl || row?.card_image_url || '',
                          heroImageUrl: row?.cardImageUrl || row?.card_image_url || '',
                        }, 'hero');
                        return (
                          <a class="collection-tile" href={inventoryListingHref(row)} draggable="false">
                            <ScanImage class="collection-tile-art" letterClass="collection-tile-art scan-letter" src={src} label={row?.cardName || row?.name || 'Listing'} alt={row?.cardName || 'Listing'} />
                            <span class="collection-tile-body">
                              <strong class="thread-title">{row?.cardName || row?.name || 'Listing'}</strong>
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
