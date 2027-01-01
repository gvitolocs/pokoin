import { createEffect, createMemo, createSignal, For, onSettled, Show } from 'solid-js';
import { deckCardImageUrl, virtualWindow } from './deck-format.js';
import { InfoCircleIcon } from './DeckIcons.jsx';

const LONG_PRESS_MS = 460;
const CARD_GAP = 10;

function tileMinWidth(zoom) {
  // Zoom 1..9 scales card width cleanly from dense to roomy.
  const z = Math.max(1, Math.min(9, Math.round(Number(zoom) || 5)));
  return Math.round(86 + z * 16);
}

/** Windowed card browser grid: draws only visible rows so 30,000+ cards stay smooth. */
export default function VirtualCardGrid(props) {
  let scroller;
  const [scrollTop, setScrollTop] = createSignal(0);
  const [viewportW, setViewportW] = createSignal(640);
  const [viewportH, setViewportH] = createSignal(720);

  const columns = createMemo(() => {
    const w = Math.max(220, viewportW() - 2);
    const minW = tileMinWidth(props.zoom);
    return Math.max(2, Math.floor((w + CARD_GAP) / (minW + CARD_GAP)));
  });

  const cellWidth = createMemo(() => {
    const cols = columns();
    const w = Math.max(220, viewportW() - 2);
    return (w - (cols - 1) * CARD_GAP) / cols;
  });

  const rowHeight = createMemo(() => {
    // 63:88 card art + compact caption below.
    return Math.round(cellWidth() * (88 / 63) + 42);
  });

  const win = createMemo(() => virtualWindow({
    totalItems: (props.cards || []).length,
    columns: columns(),
    rowHeight: rowHeight(),
    scrollTop: scrollTop(),
    viewportHeight: viewportH(),
    overscanRows: 2,
  }));

  const visibleSlice = createMemo(() => {
    const list = props.cards || [];
    const w = win();
    const out = [];
    for (let i = w.startIndex; i < w.endIndex; i += 1) {
      out.push({ card: list[i], idx: i });
    }
    return out;
  });

  function measure() {
    if (!scroller) return;
    setViewportW(scroller.clientWidth || 640);
    setViewportH(scroller.clientHeight || 720);
  }

  onSettled(() => {
    measure();
    props.onColumns?.(columns());
    let ro = null;
    if (typeof ResizeObserver === 'function' && scroller) {
      ro = new ResizeObserver(() => measure());
      ro.observe(scroller);
    }
    const onResize = () => measure();
    window.addEventListener('resize', onResize);
    return () => {
      ro?.disconnect();
      window.removeEventListener('resize', onResize);
    };
  });

  createEffect(columns, (c) => { props.onColumns?.(c); });

  // Keep the keyboard-selected card scrolled into view.
  createEffect(() => props.activeIndex, (idx) => {
    if (!scroller || idx < 0) return;
    const cols = columns();
    const row = Math.floor(idx / cols);
    const rh = rowHeight();
    const top = row * rh;
    const bottom = top + rh;
    if (top < scroller.scrollTop) scroller.scrollTop = top;
    else if (bottom > scroller.scrollTop + scroller.clientHeight) {
      scroller.scrollTop = Math.max(0, bottom - scroller.clientHeight);
    }
  });

  // Reset scroll when result list changes drastically (search / filter).
  createEffect(() => (props.cards || []).length, () => {
    if (scroller && scroller.scrollTop > win().totalHeight) {
      scroller.scrollTop = 0;
      setScrollTop(0);
    }
  });

  let pressTimer = 0;
  let longPressed = false;

  function startPress(card) {
    longPressed = false;
    window.clearTimeout(pressTimer);
    pressTimer = window.setTimeout(() => {
      longPressed = true;
      props.onInspect?.(card);
    }, LONG_PRESS_MS);
  }

  function endPress() {
    window.clearTimeout(pressTimer);
  }

  return (
    <div
      class="dk-vgrid-scroll"
      ref={(node) => { scroller = node; props.scrollRef?.(node); }}
      onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}
      role="listbox"
      aria-label="Cards"
    >
      <Show
        when={(props.cards || []).length}
        fallback={<div class="dk-vgrid-empty">No matching cards</div>}
      >
        <div class="dk-vgrid-spacer" style={{ height: `${win().totalHeight}px` }}>
          <div
            class="dk-vgrid-window"
            style={{
              transform: `translateY(${win().offsetTop}px)`,
              'grid-template-columns': `repeat(${columns()}, minmax(0, 1fr))`,
              gap: `${CARD_GAP}px`,
            }}
          >
            <For each={visibleSlice()}>
              {(entry) => {
                const card = () => entry.card;
                const qty = () => props.qtyOf?.(card()) || 0;
                const limit = () => props.limitOf?.(card());
                const owned = () => props.ownedOf?.(card()) || 0;
                const isActive = () => props.activeIndex === entry.idx;
                const img = () => deckCardImageUrl(card().image);

                return (
                  <article
                    role="option"
                    aria-selected={String(isActive())}
                    class={['dk-card-tile', { 'in-deck': qty() > 0, 'is-active': isActive() }]}
                    style={{ height: `${rowHeight() - CARD_GAP}px` }}
                    onPointerDown={(e) => {
                      if (e.target.closest('button')) return;
                      if (e.pointerType === 'touch') startPress(card());
                    }}
                    onPointerUp={endPress}
                    onPointerCancel={endPress}
                    onPointerMove={endPress}
                    onClick={() => {
                      if (longPressed) {
                        longPressed = false;
                        return;
                      }
                      props.onFocusIndex?.(entry.idx);
                      props.onAdd?.(card());
                    }}
                  >
                    <div class="dk-card-art">
                      <Show when={img()} fallback={<span class="dk-card-fallback">{card().name}</span>}>
                        <img src={img()} alt={card().name} loading="lazy" decoding="async" />
                      </Show>

                      <Show when={owned() > 0}>
                        <span class="dk-card-owned" title={`Owned: ${owned()}`}>✓</span>
                      </Show>

                      <button
                        type="button"
                        class="dk-card-info-btn"
                        aria-label={`Details for ${card().name}`}
                        onClick={(e) => {
                          e.stopPropagation();
                          props.onInspect?.(card());
                        }}
                      >
                        <InfoCircleIcon size={15} />
                      </button>

                      <Show when={qty() > 0}>
                        <div class="dk-card-stepper" onClick={(e) => e.stopPropagation()}>
                          <button
                            type="button"
                            aria-label={`Remove ${card().name}`}
                            onClick={() => props.onRemove?.(card())}
                          >
                            −
                          </button>
                          <span class="dk-card-qty">
                            {limit() ? `${qty()}/${limit()}` : qty()}
                          </span>
                          <button
                            type="button"
                            aria-label={`Add ${card().name}`}
                            onClick={() => props.onAdd?.(card())}
                          >
                            +
                          </button>
                        </div>
                      </Show>
                    </div>

                    <div class="dk-card-cap">
                      <span class="dk-card-name">{card().name}</span>
                      <span class="dk-card-sub">{card().number || card().set || card().kind}</span>
                    </div>
                  </article>
                );
              }}
            </For>
          </div>
        </div>
      </Show>
    </div>
  );
}
