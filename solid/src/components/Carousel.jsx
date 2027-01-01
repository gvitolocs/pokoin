import { createEffect, createMemo, createSignal, For, Repeat, Show } from 'solid-js';
import { bindRailControls, stepRail } from '@market/rail-scroll.js';
import CardSelectGrid from './CardSelectGrid.jsx';
import CardTile from './CardTile.jsx';
import { gameHref } from '@market/game.js';

export function SkeletonTile(props) {
  return (
    <div
      class={[props.layout === 'list' ? 'tile tile-skel tile-row' : 'tile tile-skel', { 'tile-cut tile-album': props.album }]}
      aria-hidden="true"
    >
      <span class="tile-art"><span class="tile-ph" /></span>
      {/* A quote tile has no caption block, so its skeleton must not reserve one either. */}
      <Show when={!props.quote || props.layout === 'list'}>
        <div class="tile-meta">
          <Show
            when={props.album}
            fallback={(
              // The real tile's line boxes (name, identity, price) around the bars, so a
              // rail that fills in keeps its height (market Carousel.jsx SkeletonTile).
              <>
                <strong><span class="skel-line skel-inline" /></strong>
                <em class="tile-id"><span class="skel-line skel-line-sm skel-inline" /></em>
                <Show when={props.layout !== 'list'}>
                  <span class="price"><span class="skel-line skel-line-sm skel-inline" /></span>
                </Show>
              </>
            )}
          >
            <span class="skel-line skel-line-sm" />
          </Show>
        </div>
      </Show>
    </div>
  );
}

/** Tiles that fill this window's width, and two more: the narrowest rail tile is about 190 px. */
const tilesInView = () => Math.ceil((typeof innerWidth === 'undefined' ? 1440 : innerWidth) / 190) + 2;

/**
 * Horizontal rail. Tiles are keyed by
 * card identity, so a rail that gains cards (progressive paint, priced
 * refresh) only inserts or patches the changed tiles. It builds the tiles in
 * view; the ones beyond its edge come as soon as a pointer, a finger or the
 * keyboard reaches the rail.
 */
export default function Carousel(props) {
  let scroller;
  const ready = () => Boolean(props.cards?.length);
  const first = tilesInView();
  const [reached, setReached] = createSignal(false);
  const reach = () => setReached(true);
  const shown = createMemo(() => (reached() ? props.cards : props.cards?.slice(0, first)) || []);
  createEffect(
    () => [shown().length, props.placeholders || 0],
    () => {
      // Solid uses the returned rail unbind as this effect's cleanup.
      return bindRailControls(scroller);
    },
  );
  return (
    <Show when={ready() || (props.placeholders || 0) > 0}>
      <section class="carousel">
        <div class="carousel-head">
          <div class="carousel-title">
            <h2>{props.title}</h2>
            <Show when={props.subtitle}><p>{props.subtitle}</p></Show>
          </div>
          <Show when={props.href}><a class="see-all" href={gameHref(props.href)}>See more →</a></Show>
        </div>
        <div class="rail-wrap" onPointerEnter={reach} onTouchStart={reach} onFocusIn={reach}>
          <button class="rail-prev" type="button" onClick={() => stepRail(scroller, -1)} aria-label="Previous">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"><path d="m15.75 19.5-7.5-7.5 7.5-7.5" /></svg>
          </button>
          <div class="rail-scroll" ref={(node) => { scroller = node; }}>
            <CardSelectGrid class="carousel-track" cards={ready() ? props.cards : []}>
              <Show when={ready()} fallback={<Repeat count={props.placeholders || 0}>{() => <SkeletonTile />}</Repeat>}>
                <For each={shown()}>
                  {(card, index) => <CardTile card={card} rank={index()} eagerLimit={props.eagerLimit || 0} currency={props.currency} />}
                </For>
              </Show>
            </CardSelectGrid>
          </div>
          <button class="rail-next" type="button" onClick={() => stepRail(scroller, 1)} aria-label="Next">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"><path d="m8.25 4.5 7.5 7.5-7.5 7.5" /></svg>
          </button>
        </div>
      </section>
    </Show>
  );
}
