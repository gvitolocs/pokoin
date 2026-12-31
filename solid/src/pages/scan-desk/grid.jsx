import { PriceFallbackAlert } from './pickers.jsx';
import { createMemo, createSignal, For, onSettled, Show } from 'solid-js';
import { clampGridZoom, gridZoomSpec, gridZoomStyle } from '@market/grid-zoom.js';
import {
  CardIdentity,
  CardThumb,
  ConditionControl,
  FlagControls,
  FinishControl,
  LanguageControl,
  LocationControl,
  PickBox,
  PriceControl,
  PricingChip,
  QuantityControl,
  recognitionState,
  RemoveButton,
  RowCommentButton,
  RowPhotoButton,
  slotTitle,
} from './rows.jsx';
import { watch } from './watch.js';

/** Tiles drawn before the seller asks for the next page. */
const GRID_PAGE = 200;
/** Default tile gap in pixels for fallback column math. */
const GRID_GAP = 10;

/**
 * How many tiles fit in a row of a rendered grid: the tracks the browser laid
 * out, or the same count worked out from the width when they cannot be read.
 */
export function gridColumnCount(el, zoom) {
  if (!el || typeof window === 'undefined') return 1;
  let tracks = 0;
  try {
    tracks = (String(window.getComputedStyle(el).gridTemplateColumns || '').match(/[\d.]+px/g) || []).length;
  } catch (_) {
    tracks = 0;
  }
  if (tracks > 0) return tracks;
  const width = Number(el.clientWidth) || 0;
  const tileMin = gridZoomSpec(zoom).tileMinPx;
  return Math.max(1, Math.floor((width + GRID_GAP) / (tileMin + GRID_GAP)));
}

/**
 * One card of the batch as a visual tile with full Table-view control parity
 * at every zoom level (1..9):
 *   - Zoom 1..7: sleek card-first vertical tiles (6 columns dense → 3 columns showcase)
 *   - Zoom 8..9: balanced horizontal 2-pane inspection cards (art left, controls right)
 * Every tile exposes language, condition, finish, flags (1st/S/A), location +
 * slot, quantity, price, pricing strategy chip, market links, version select,
 * and full-size hover zoom.
 */
export function QueueTile(props) {
  const row = () => props.row;
  const zoom = () => clampGridZoom(props.zoom);
  const state = () => recognitionState(row(), { problem: props.problem, hidePrice: props.hidePrice });

  return (
    <div
      class={[
        'scan-tile',
        {
          focused: props.focused,
          selected: props.selected,
          picked: props.picked,
          done: row().status === 'submitted',
          'is-split': zoom() >= 8,
        },
      ]}
      data-zoom={zoom()}
      role="row"
      aria-selected={String(Boolean(props.focused || props.selected))}
      data-row={row().id}
      data-morph-card="true"
      onMouseDown={(event) => {
        if (event.target.closest('input,select,button,textarea,a')) return;
        props.onFocus(event);
      }}
    >
      <div class="scan-tile-head">
        <span class="c-num">
          <PickBox row={row()} index={props.index} picked={props.picked} onTogglePick={props.onTogglePick} />
        </span>
        <span class={`c-state tone-${state().tone}`}>{state().label}</span>
        <span class="c-remove">
          <RowPhotoButton row={row()} closed={props.closed} onClick={() => props.onOpenPhotos?.()} />
          <RowCommentButton row={row()} closed={props.closed} onClick={() => props.onOpenComment?.()} />
          <RemoveButton row={row()} closed={props.closed} onRemove={props.onRemove} />
        </span>
      </div>

      <div class="scan-tile-main">
        <div class="scan-tile-art-col">
          <CardThumb row={row()} image={props.image} closed={props.closed} />
        </div>

        <div class="scan-tile-body">
          <CardIdentity
            row={row()}
            closed={props.closed}
            replacing={props.replacing}
            preferredLanguage={props.preferredLanguage}
            remapTried={props.remapTried}
            onPick={(cardId, printing) => props.onPick(cardId, printing)}
            onReplaceDone={() => props.onReplaceDone()}
            onOpenMarketSource={props.onOpenMarketSource}
          />

          <div class="scan-tile-controls">
            <div class="scan-tile-attrs">
              <span class="c-lang"><LanguageControl row={row()} closed={props.closed} onPatch={props.onPatch} /></span>
              <span class="c-cond"><ConditionControl row={row()} closed={props.closed} onPatch={props.onPatch} /></span>
              <span class="c-finish"><FinishControl row={row()} closed={props.closed} onPatch={props.onPatch} /></span>
            </div>

            <div class="scan-tile-meta-row">
              <span class="c-flags"><FlagControls row={row()} closed={props.closed} onPatch={props.onPatch} /></span>
              <span class="c-loc" title={slotTitle(props.slot)}>
                <LocationControl row={row()} slot={props.slot} boxes={props.boxes} closed={props.closed} onPatch={props.onPatch} />
              </span>
            </div>
          </div>

          <div class="scan-tile-foot">
            <div class="scan-tile-price-bar">
              <label class="scan-tile-qty-box" title="Cards in this row (1–99)">
                <span class="scan-tile-qty-x" aria-hidden="true">×</span>
                <span class="c-qty">
                  <QuantityControl row={row()} index={props.index} closed={props.closed} onPatch={props.onPatch} />
                </span>
              </label>

              <Show when={!props.hidePrice}>
                <div
                  class={[
                    'scan-tile-price-box',
                    'c-price',
                    {
                      suggested: row().priceSuggested,
                      'has-reason': Boolean(props.priceReason) && !(Number(row().pricePkn) > 0),
                    },
                  ]}
                >
                  <span class="scan-tile-cur">{props.priceCurrency}</span>
                  <PriceControl
                    row={row()}
                    closed={props.closed}
                    priceCurrency={props.priceCurrency}
                    priceOnLoad={props.priceOnLoad}
                    priceReason={props.priceReason}
                    onPatch={props.onPatch}
                    onPriceEdited={props.onPriceEdited}
                    onPriceEmptied={props.onPriceEmptied}
                  />
                </div>
              </Show>
            </div>

            <Show when={!props.hidePrice && (props.pricingChip || props.priceFallback)}>
              <div class="c-price-tools scan-tile-price-tools">
                <Show when={props.pricingChip}>
                  <PricingChip
                    chip={props.pricingChip}
                    reason={props.priceReason}
                    closed={props.closed}
                    onClick={props.onPricingChip}
                  />
                </Show>
                <Show when={props.priceFallback}>
                  <PriceFallbackAlert
                    fallback={props.priceFallback}
                    priceCurrency={props.priceCurrency}
                    disabled={props.closed}
                    onPickFallback={props.onPickFallback}
                  />
                </Show>
              </div>
            </Show>

            <Show when={!props.hidePrice && props.priceReason}>
              <small class="c-price-reason scan-tile-price-reason" title={props.priceReason}>{props.priceReason}</small>
            </Show>
          </div>
        </div>
      </div>
    </div>
  );
}

/**
 * The batch as tiles, beside the table. It draws the desk's own row list, tick
 * set, focus and slots and calls the desk's own row handlers, so a row edited
 * here is the same row edited there: the view is a second rendering, never a
 * second state.
 */
export function QueueGrid(props) {
  const [limit, setLimit] = createSignal(GRID_PAGE);
  const [columns, setColumns] = createSignal(1);
  let host = null;

  const zoomLevel = () => clampGridZoom(props.zoom?.());
  const visible = createMemo(() => props.rows().slice(0, limit()));
  const remaining = () => Math.max(0, props.rows().length - visible().length);

  // A different batch is a different set of cards: start the tiles from the front.
  watch(() => props.batchKey(), () => { setLimit(GRID_PAGE); });

  const measure = () => {
    const next = gridColumnCount(host, zoomLevel());
    if (next !== columns()) setColumns(next);
  };
  // The tiles per row follow the grid's width; a longer batch can also bring or
  // take away the page's scrollbar, which changes it.
  watch(() => [props.rows().length, props.collection(), zoomLevel()], measure);
  onSettled(() => {
    measure();
    const onResize = () => measure();
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  });

  props.api?.({ columns: () => columns(), count: () => visible().length });

  return (
    <div
      class={['scan-queue', 'scan-grid', { 'intent-collection': props.collection() }]}
      data-zoom={zoomLevel()}
      style={gridZoomStyle(zoomLevel())}
      role="grid"
      aria-label="Scan queue"
      tabindex={0}
      ref={(el) => { host = el; props.setHost?.(el); }}
    >
      <Show when={props.rows().length === 0}>
        <p class="scan-empty">{props.emptyText()}</p>
      </Show>
      <For each={visible()} keyed={(row) => row.id}>
        {(row) => (
          <QueueTile
            boxes={props.boxes?.() || []}
            row={row()}
            zoom={zoomLevel()}
            index={props.numbers().get(row().id)}
            focused={row().id === props.focusedId()}
            selected={props.selected().has(row().id)}
            picked={props.picked().has(row().id)}
            problem={props.problemOf(row())}
            priceOnLoad={props.priceOnLoadOf(row())}
            pricingChip={props.collection() ? null : props.chipOf(row())}
            marketRef={props.collection() ? null : props.marketOf?.(row())}
            priceReason={props.reasonOf(row())}
            priceFallback={props.fallbackOf ? props.fallbackOf(row()) : null}
            onPickFallback={props.onPickFallback ? (pkn, sourceId) => props.onPickFallback(row().id, pkn, sourceId) : undefined}
            image={props.images()[row().id]}
            closed={props.closed()}
            hidePrice={props.collection()}
            priceCurrency={props.priceCurrency()}
            slot={props.slots().get(row().id)}
            replacing={props.replacing() === row().id}
            preferredLanguage={props.defaults().language}
            remapTried={props.remapTried}
            onTogglePick={props.closed() ? undefined : (opts) => props.onTogglePick(row().id, opts)}
            onFocus={(event) => props.onFocusRow(event, row().id)}
            onPatch={(changes) => props.onPatch(row().id, changes)}
            onPick={(cardId, printing) => props.onPick(row().id, cardId, printing)}
            onOpenPhotos={() => props.onOpenPhotos?.(row().id)}
            onOpenComment={() => props.onOpenComment?.(row().id)}
            onRemove={() => props.onRemove(row().id)}
            onReplaceDone={() => props.onReplaceDone()}
            onPriceEdited={props.onPriceEdited}
            onPriceEmptied={props.onPriceEmptied}
            onPricingChip={() => props.onPricingChip(row().id)}
            onOpenMarket={() => props.onOpenMarket?.(row().id)}
            onOpenMarketSource={props.onOpenMarketSource ? (source) => props.onOpenMarketSource(row().id, source) : undefined}
          />
        )}
      </For>
      <Show when={remaining() > 0}>
        <button
          type="button"
          class="btn scan-grid-more"
          onClick={() => setLimit((current) => current + GRID_PAGE)}
          title={`${props.rows().length} rows in this batch`}
        >
          Show {Math.min(GRID_PAGE, remaining())} more
        </button>
      </Show>
    </div>
  );
}
