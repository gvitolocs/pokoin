import { Show } from 'solid-js';
import { flagSrc } from '@market/locale.js';
import ExpansionMark from './ExpansionMark.jsx';
import SetOwnershipBadge from './SetOwnershipBadge.jsx';

/**
 * Tile 0 — collector's binder cover card placed directly before card #1 in the
 * Set desk grid (and rendered as a compact cover strip in list / empty views).
 *
 * Uses pure-DOM CSS custom properties (`--mx`, `--my`, `--rx`, `--ry`,
 * `--holo-angle`) for the 3D holographic tilt and foil glare so pointer
 * movement triggers zero Solid 2 signal re-renders. Does NOT register with
 * CardSelectGrid, so multi-select rubber-band gestures select only real cards
 * while dragging the wordmark still drags the expansion bundle reference.
 */
export default function SetCoverTile(props) {
  const list = () => props.layout === 'list';
  const hasWordmark = () => Boolean(props.wordmark);
  const showTopMark = () => Boolean(props.showTitleMark) && (list() || hasWordmark());
  const showStageMark = () => Boolean(props.showTitleMark) && !list() && !hasWordmark();
  const complete = () => Boolean(props.ownership?.complete);
  const hasOwned = () => (Number(props.ownership?.owned) || 0) > 0;

  function trackSpotlight(event) {
    const el = event.currentTarget;
    if (!el || typeof el.getBoundingClientRect !== 'function') return;
    const rect = el.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    const px = Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width));
    const py = Math.max(0, Math.min(1, (event.clientY - rect.top) / rect.height));
    el.style.setProperty('--mx', `${Math.round(px * 100)}%`);
    el.style.setProperty('--my', `${Math.round(py * 100)}%`);
    el.style.setProperty('--holo-angle', `${Math.round(108 + (px - 0.5) * 44 + (py - 0.5) * 20)}deg`);
    if (!list()) {
      const rx = ((0.5 - py) * 11).toFixed(2);
      const ry = ((px - 0.5) * 13).toFixed(2);
      el.style.setProperty('--rx', `${rx}deg`);
      el.style.setProperty('--ry', `${ry}deg`);
    }
  }

  function clearSpotlight(event) {
    const el = event.currentTarget;
    if (!el) return;
    el.style.removeProperty('--mx');
    el.style.removeProperty('--my');
    el.style.removeProperty('--rx');
    el.style.removeProperty('--ry');
    el.style.removeProperty('--holo-angle');
  }

  return (
    <header
      class={[
        'set-cover-tile',
        {
          'is-list': list(),
          'has-wordmark': hasWordmark(),
          'is-active': hasOwned(),
          'is-complete': complete(),
        },
      ]}
      onPointerMove={trackSpotlight}
      onPointerLeave={clearSpotlight}
    >
      <span class="set-cover-aura" aria-hidden="true" />
      <span class="set-cover-sheen" aria-hidden="true" />
      <Show
        when={!list()}
        fallback={(
          <>
            <div class="set-cover-list-main">
              <div class="set-cover-list-head">
                <span class="set-cover-kicker">Set</span>
                <div class="set-cover-list-title">
                  <Show when={props.printFlag}>
                    <span class="set-cover-flag">
                      <img src={flagSrc(props.printFlag.code)} alt="" width="28" height="28" />
                      <span class="sr-only">{props.printFlag.label}</span>
                    </span>
                  </Show>
                  <h1 class="set-cover-title">{props.name}</h1>
                  <Show when={showTopMark()}>
                    <span class="set-shortcut set-title-mark" aria-hidden="true">
                      <ExpansionMark
                        class="set-sym"
                        slug={props.slug}
                        setName={props.name}
                        symbolUrl={props.symbolUrl}
                      />
                    </span>
                  </Show>
                </div>
              </div>
              <SetOwnershipBadge
                variant="bar"
                loading={props.loading}
                stats={props.ownership}
                signedIn={props.signedIn}
                title={props.ownershipTitle}
              />
            </div>
            <Show when={props.wordmark}>
              <img
                class="set-cover-wordmark"
                src={props.wordmark}
                alt=""
                draggable="true"
                onDragStart={props.onWordmarkDragStart}
              />
            </Show>
          </>
        )}
      >
        <div class="set-cover-top">
          <span class="set-cover-kicker">Set</span>
          <div class="set-cover-badges">
            <Show when={showTopMark()}>
              <span class="set-shortcut set-cover-mark" aria-hidden="true">
                <ExpansionMark
                  class="set-sym"
                  slug={props.slug}
                  setName={props.name}
                  symbolUrl={props.symbolUrl}
                />
              </span>
            </Show>
            <Show when={props.printFlag}>
              <span class="set-cover-flag">
                <img src={flagSrc(props.printFlag.code)} alt="" width="22" height="22" />
                <span class="sr-only">{props.printFlag.label}</span>
              </span>
            </Show>
          </div>
        </div>

        <div class="set-cover-stage">
          <Show
            when={hasWordmark()}
            fallback={(
              <Show when={showStageMark()}>
                <div class="set-cover-emblem" aria-hidden="true">
                  <span class="set-shortcut set-cover-stage-mark">
                    <ExpansionMark
                      class="set-sym"
                      slug={props.slug}
                      setName={props.name}
                      symbolUrl={props.symbolUrl}
                    />
                  </span>
                </div>
              </Show>
            )}
          >
            <div class="set-cover-art">
              <img
                class="set-cover-wordmark"
                src={props.wordmark}
                alt=""
                draggable="true"
                onDragStart={props.onWordmarkDragStart}
              />
            </div>
          </Show>
          <h1 class="set-cover-title">{props.name}</h1>
        </div>

        <div class="set-cover-foot">
          <SetOwnershipBadge
            variant="tile"
            loading={props.loading}
            stats={props.ownership}
            signedIn={props.signedIn}
            title={props.ownershipTitle}
          />
        </div>
      </Show>
    </header>
  );
}
