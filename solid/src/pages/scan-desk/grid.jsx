import { createMemo, createSignal, For, onSettled, Show } from 'solid-js';
import { gridZoomStyle } from '@market/grid-zoom.js';
import {
  CardIdentity,
  CardThumb,
  ConditionControl,
  FlagControls,
  FinishControl,
  LanguageControl,
  LocationControl,
  MarketLink,
  PickBox,
  PriceControl,
  PricingChip,
  QuantityControl,
  recognitionState,
  RemoveButton,
  slotTitle,
} from './rows.jsx';
import { watch } from './watch.js';

/** Tiles drawn before the seller asks for the next page. */
const GRID_PAGE = 200;
/** The tile width the CSS asks for and the gap it leaves between tiles. */
const GRID_TILE_MIN = 340;
const GRID_GAP = 10;

/**
 * How many tiles fit in a row of a rendered grid: the tracks the browser laid
 * out, or the same count worked out from the width when they cannot be read.
 */
export function gridColumnCount(el) {
  if (!el || typeof window === 'undefined') return 1;
  let tracks = 0;
  try {
    tracks = (String(window.getComputedStyle(el).gridTemplateColumns || '').match(/[\d.]+px/g) || []).length;
  } catch (_) {
    tracks = 0;
  }
  if (tracks > 0) return tracks;
  const width = Number(el.clientWidth) || 0;
  return Math.max(1, Math.floor((width + GRID_GAP) / (GRID_TILE_MIN + GRID_GAP)));
}

/**
 * One card of the batch as a tile: the same row the table draws, read top to
 * bottom instead of across. Every control is the row's own component, so a
 * change made here is the same write made there.
 */
export function QueueTile(props) {
  const row = () => props.row;
  const state = () => recognitionState(row(), { problem: props.problem, hidePrice: props.hidePrice });
  return (
    <div
      class={['scan-tile', { focused: props.focused, selected: props.selected, picked: props.picked, done: row().status === 'submitted' }]}
      role="row"
      aria-selected={String(Boolean(props.focused || props.selected))}
      data-row={row().id}
      onMouseDown={(event) => {
        if (event.target.closest('input,select,button,textarea')) return;
        props.onFocus(event);
      }}
    >
      <div class="scan-tile-head">
        <span class="c-num">
          <PickBox row={row()} index={props.index} picked={props.picked} onTogglePick={props.onTogglePick} />
        </span>
        <span class={`c-state tone-${state().tone}`}>{state().label}</span>
        <span class="c-remove"><RemoveButton row={row()} closed={props.closed} onRemove={props.onRemove} /></span>
      </div>
      <div class="scan-tile-body">
        <div class="scan-tile-media">
          <CardThumb row={row()} image={props.image} closed={props.closed} />
        </div>
        <div class="scan-tile-info">
          <CardIdentity
            row={row()}
            closed={props.closed}
            replacing={props.replacing}
            preferredLanguage={props.preferredLanguage}
            remapTried={props.remapTried}
            onPick={(cardId) => props.onPick(cardId)}
            onReplaceDone={() => props.onReplaceDone()}
            onOpenMarketSource={props.onOpenMarketSource}
          />
          <div class="scan-tile-attrs">
            <span class="c-lang"><LanguageControl row={row()} closed={props.closed} onPatch={props.onPatch} /></span>
            <span class="c-cond"><ConditionControl row={row()} closed={props.closed} onPatch={props.onPatch} /></span>
            <span class="c-finish"><FinishControl row={row()} closed={props.closed} onPatch={props.onPatch} /></span>
            <span class="c-flags"><FlagControls row={row()} closed={props.closed} onPatch={props.onPatch} /></span>
          </div>
          <span class="c-loc" title={slotTitle(props.slot)}>
            <LocationControl row={row()} slot={props.slot} closed={props.closed} onPatch={props.onPatch} />
          </span>
          <div class="scan-tile-foot">
            <span class="scan-tile-field scan-tile-qty">
              <em class="scan-tile-cap">Qty</em>
              <span class="c-qty"><QuantityControl row={row()} index={props.index} closed={props.closed} onPatch={props.onPatch} /></span>
            </span>
            <Show when={!props.hidePrice}>
              <span class="scan-tile-field scan-tile-price">
                <em class="scan-tile-cap">Price · {props.priceCurrency}</em>
            <span class={['c-price', { suggested: row().priceSuggested }]}>
              <PriceControl
                row={row()}
                closed={props.closed}
                priceCurrency={props.priceCurrency}
                priceOnLoad={props.priceOnLoad}
                onPatch={props.onPatch}
                onPriceEdited={props.onPriceEdited}
                onPriceEmptied={props.onPriceEmptied}
              />
              <span class="c-price-tools">
                <PricingChip
                  chip={props.pricingChip}
                  reason={props.priceReason}
                  closed={props.closed}
                  onClick={props.onPricingChip}
                />
                <MarketLink marketRef={props.marketRef} closed={props.closed} onOpen={props.onOpenMarket} />
              </span>
              <Show when={props.priceReason}>
                <small class="c-price-reason" title={props.priceReason}>{props.priceReason}</small>
              </Show>
            </span>
          </span>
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
 *
 * What belongs to a row arrives as an accessor (`props.rows()`), so a tile keeps
 * reading the live value, and what writes arrives as an id-taking handler, so
 * the whole grid needs one closure per handler instead of one per row.
 * `marketOf(row)` is the row's reference market (`{ label, title }`), and
 * `onOpenMarket(rowId)` opens it — the link beside the pricing chip.
 * `api` receives `{ columns, count }` — how the arrows move from tile to tile,
 * and how many tiles are actually drawn, which is the paging limit. `setHost`
 * receives the element, so the desk can scroll a focused row into view and take
 * the keyboard back from it, exactly as it does with the table's own element.
 */
export function QueueGrid(props) {
  const [limit, setLimit] = createSignal(GRID_PAGE);
  const [columns, setColumns] = createSignal(1);
  let host = null;

  const visible = createMemo(() => props.rows().slice(0, limit()));
  const remaining = () => Math.max(0, props.rows().length - visible().length);

  // A different batch is a different set of cards: start the tiles from the front.
  watch(() => props.batchKey(), () => { setLimit(GRID_PAGE); });

  const measure = () => {
    const next = gridColumnCount(host);
    if (next !== columns()) setColumns(next);
  };
  // The tiles per row follow the grid's width; a longer batch can also bring or
  // take away the page's scrollbar, which changes it.
  watch(() => [props.rows().length, props.collection(), props.zoom?.()], measure);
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
      style={gridZoomStyle(props.zoom?.())}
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
            row={row()}
            index={props.numbers().get(row().id)}
            focused={row().id === props.focusedId()}
            selected={props.selected().has(row().id)}
            picked={props.picked().has(row().id)}
            problem={props.problemOf(row())}
            priceOnLoad={props.priceOnLoadOf(row())}
            pricingChip={props.collection() ? null : props.chipOf(row())}
            marketRef={props.collection() ? null : props.marketOf?.(row())}
            priceReason={props.reasonOf(row())}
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
            onPick={(cardId) => props.onPick(row().id, cardId)}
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
