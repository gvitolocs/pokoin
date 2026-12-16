import { createMemo, createSignal, For, Match, onSettled, Show, Switch } from 'solid-js';
import { clampGridZoom, gridZoomSpec, gridZoomStyle } from '@market/grid-zoom.js';
import { conditionChipSrc } from '@market/listing-meta.js';
import { flagSrc } from '@market/locale.js';
import { FINISHES, slotText } from '@market/scan-model.js';
import { formatSellerPrice, priceInputFromPkn, sellerListCurrency } from '@market/seller-currency.js';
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
/** Default tile gap in pixels for fallback column math. */
const GRID_GAP = 10;

function finishShortLabel(foilState) {
  if (!foilState || foilState === 'standard') return '';
  return FINISHES.find((f) => f.value === foilState)?.label || foilState;
}

function compactSetLine(row) {
  return [row?.setName, row?.collectorNumber].filter(Boolean).join(' · ');
}

function compactPriceText(row, { priceCurrency, priceOnLoad, reason = '', includeCurrency = false } = {}) {
  const currency = priceCurrency || sellerListCurrency();
  const hasPrice = Number(row?.pricePkn) > 0;
  if (hasPrice) {
    if (includeCurrency) {
      const formatted = formatSellerPrice(row.pricePkn, currency);
      if (formatted) return formatted;
    }
    const raw = priceInputFromPkn(row.pricePkn, currency);
    if (currency !== 'PKN') {
      const num = Number(raw);
      if (Number.isFinite(num)) return includeCurrency ? `${num.toFixed(2)} ${currency}` : num.toFixed(2);
    }
    return includeCurrency ? `${raw} ${currency}` : raw;
  }
  if (reason) return 'no price';
  if (priceOnLoad) return 'on load';
  return '—';
}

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
 * One card of the batch as a tile with zoom-appropriate information architecture:
 *   - Zoom 1..2: compact card-first poster shelves (no cramped form controls)
 *   - Zoom 3:    quick-edit strip with inline qty & price
 *   - Zoom 4..7: progressively roomier vertical workbench tiles
 *   - Zoom 8..9: horizontal 2-pane inspection cards (art left, controls right)
 * Unidentified or actively-replacing rows always render the full workbench so
 * the seller can pick a printing at any zoom level.
 */
export function QueueTile(props) {
  const row = () => props.row;
  const zoom = () => clampGridZoom(props.zoom);
  const state = () => recognitionState(row(), { problem: props.problem, hidePrice: props.hidePrice });
  const canCompact = () => Boolean(row().cardId) && !props.replacing;
  const mode = () => {
    if (!canCompact()) return 'full';
    const z = zoom();
    if (z <= 2) return 'poster';
    if (z === 3) return 'quick';
    return 'full';
  };
  const cardTitle = () => row().cardName || (row().cardId ? `#${row().cardId}` : 'Not identified');
  const setLine = () => compactSetLine(row());
  const qty = () => Math.max(1, Number(row().quantity) || 1);
  const lang = () => row().language || 'EN';
  const finishLabel = () => finishShortLabel(row().foilState);
  const locSummary = () => {
    const base = String(row().location || '').trim();
    if (!base) return '';
    return `${base}${slotText(props.slot) || ''}`;
  };
  const hasPrice = () => Number(row().pricePkn) > 0;
  const priceSummary = () => compactPriceText(row(), {
    priceCurrency: props.priceCurrency,
    priceOnLoad: props.priceOnLoad,
    reason: props.priceReason,
    includeCurrency: zoom() === 2,
  });

  return (
    <div
      class={[
        'scan-tile',
        `is-${mode()}`,
        {
          focused: props.focused,
          selected: props.selected,
          picked: props.picked,
          done: row().status === 'submitted',
        },
      ]}
      data-zoom={zoom()}
      role="row"
      aria-selected={String(Boolean(props.focused || props.selected))}
      data-row={row().id}
      onMouseDown={(event) => {
        if (event.target.closest('input,select,button,textarea,a')) return;
        props.onFocus(event);
      }}
    >
      <Switch>
        <Match when={mode() === 'poster'}>
          <div class="scan-tile-media">
            <CardThumb row={row()} image={props.image} closed={props.closed} />
            <div class="scan-tile-overlay-top">
              <span class="c-num scan-tile-overlay-pick">
                <PickBox row={row()} index={props.index} picked={props.picked} onTogglePick={props.onTogglePick} />
              </span>
              <span class="scan-tile-overlay-right">
                <Show when={qty() > 1}>
                  <span class="scan-tile-qty-pill" title={`${qty()} copies`}>×{qty()}</span>
                </Show>
                <span class={`scan-tile-dot tone-${state().tone}`} title={state().label} aria-label={state().label} />
                <span class="c-remove scan-tile-overlay-remove">
                  <RemoveButton row={row()} closed={props.closed} onRemove={props.onRemove} />
                </span>
              </span>
            </div>
          </div>
          <div class="scan-tile-poster-info">
            <strong class="scan-tile-title" title={cardTitle()}>{cardTitle()}</strong>
            <Show when={zoom() >= 2 && setLine()}>
              <span class="scan-tile-sub" title={setLine()}>{setLine()}</span>
            </Show>
            <div class="scan-tile-meta-bar">
              <span class="scan-tile-badges">
                <img class="scan-lang-flag" src={flagSrc(lang())} alt={lang()} title={lang()} width="16" height="16" />
                <img class="scan-cond-chip" src={conditionChipSrc(row().condition)} alt={row().condition} title={row().condition} width="24" height="17" />
              </span>
              <Show
                when={!props.hidePrice}
                fallback={<span class="scan-tile-price-val muted">×{qty()}</span>}
              >
                <span
                  class={['scan-tile-price-val', { muted: !hasPrice(), suggested: Boolean(row().priceSuggested), warn: !hasPrice() && Boolean(props.priceReason) }]}
                  title={hasPrice()
                    ? `${compactPriceText(row(), { priceCurrency: props.priceCurrency, includeCurrency: true })}`
                    : (props.priceReason || priceSummary())}
                >
                  {priceSummary()}
                </span>
              </Show>
            </div>
          </div>
        </Match>

        <Match when={mode() === 'quick'}>
          <div class="scan-tile-head">
            <span class="c-num">
              <PickBox row={row()} index={props.index} picked={props.picked} onTogglePick={props.onTogglePick} />
            </span>
            <span class={`c-state tone-${state().tone}`}>{state().label}</span>
            <span class="c-remove"><RemoveButton row={row()} closed={props.closed} onRemove={props.onRemove} /></span>
          </div>
          <CardThumb row={row()} image={props.image} closed={props.closed} />
          <div class="scan-tile-quick-ident">
            <strong class="scan-tile-title" title={cardTitle()}>{cardTitle()}</strong>
            <Show when={setLine()}>
              <span class="scan-tile-sub" title={setLine()}>{setLine()}</span>
            </Show>
          </div>
          <div class="scan-tile-quick-attrs">
            <span class="c-lang"><LanguageControl row={row()} closed={props.closed} onPatch={props.onPatch} /></span>
            <span class="c-cond"><ConditionControl row={row()} closed={props.closed} onPatch={props.onPatch} /></span>
            <Show when={finishLabel()}>
              <span class="scan-tile-pill" title={finishLabel()}>{finishLabel()}</span>
            </Show>
            <Show when={locSummary()}>
              <span class="scan-tile-loc-pill" title={slotTitle(props.slot) || locSummary()}>{locSummary()}</span>
            </Show>
          </div>
          <div class="scan-tile-foot is-quick">
            <span class="scan-tile-field is-qty">
              <span class="c-qty"><QuantityControl row={row()} index={props.index} closed={props.closed} onPatch={props.onPatch} /></span>
            </span>
            <Show when={!props.hidePrice}>
              <span class="scan-tile-field is-price">
                <span class={['c-price', { suggested: row().priceSuggested }]}>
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
                </span>
              </span>
            </Show>
          </div>
        </Match>

        <Match when={mode() === 'full'}>
          <div class="scan-tile-head">
            <span class="c-num">
              <PickBox row={row()} index={props.index} picked={props.picked} onTogglePick={props.onTogglePick} />
            </span>
            <span class={`c-state tone-${state().tone}`}>{state().label}</span>
            <span class="c-remove"><RemoveButton row={row()} closed={props.closed} onRemove={props.onRemove} /></span>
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
                <span class="scan-tile-field is-qty">
                  <em class="scan-tile-cap">Qty</em>
                  <span class="c-qty"><QuantityControl row={row()} index={props.index} closed={props.closed} onPatch={props.onPatch} /></span>
                </span>
                <Show when={!props.hidePrice}>
                  <span class="scan-tile-field is-price">
                    <em class="scan-tile-cap">Price · {props.priceCurrency}</em>
                    <span class={['c-price', { suggested: row().priceSuggested }]}>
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
        </Match>
      </Switch>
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
