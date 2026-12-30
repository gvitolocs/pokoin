import { createEffect, createSignal, Show, untrack } from 'solid-js';
import { interpolateSmoothNumber } from '../lib/smooth-number.js';

const RING_RADIUS = 10;
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS;

function prefersReducedMotion() {
  return typeof window !== 'undefined'
    && typeof window.matchMedia === 'function'
    && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
}

/**
 * Solid 2.0-safe integer count-up/count-down signal.
 *
 * Uses `untrack` on setup and inside the two-argument `createEffect(source, fn)`
 * so Solid 2's STRICT_READ_UNTRACKED / WRITE_OWNED_SCOPE checks stay clean,
 * animates from 0 → N cleanly (unlike price smoothers that skip zero), and
 * cancels any pending RAF on rapid updates or disposal.
 */
function createAnimatedInt(source, durationMs = 520) {
  const [shown, setShown] = createSignal(Math.max(0, Math.round(Number(untrack(source)) || 0)));

  createEffect(source, (rawTarget) => {
    const target = Math.max(0, Math.round(Number(rawTarget) || 0));
    const start = untrack(shown);
    if (
      target === start
      || prefersReducedMotion()
      || typeof requestAnimationFrame !== 'function'
    ) {
      setShown(target);
      return undefined;
    }
    let raf = 0;
    const startedAt = typeof performance !== 'undefined' ? performance.now() : Date.now();
    const tick = (now) => {
      const next = interpolateSmoothNumber(start, target, now - startedAt, durationMs, 0.25);
      const rounded = next === target ? target : Math.round(next);
      setShown(rounded);
      if (next !== target) {
        raf = requestAnimationFrame(tick);
      }
    };
    raf = requestAnimationFrame(tick);
    return () => {
      if (raf) cancelAnimationFrame(raf);
    };
  });

  return shown;
}

/**
 * Modern animated Set completion gauge for the Set desk header.
 *
 * Keeps its DOM nodes mounted across ownership updates so the SVG completion
 * ring (`stroke-dashoffset`), linear progress fill (`transform: scaleX`), and
 * numeric readout all transition smoothly without layout shift.
 */
export default function SetOwnershipBadge(props) {
  const stats = () => props.stats || {
    owned: 0,
    total: 0,
    percent: 0,
    complete: false,
    inCollection: 0,
    inListings: 0,
  };
  const owned = () => Math.max(0, Number(stats().owned) || 0);
  const total = () => Math.max(0, Number(stats().total) || 0);
  const percent = () => Math.min(100, Math.max(0, Number(stats().percent) || 0));
  const ratio = () => (total() > 0 ? Math.min(1, Math.max(0, owned() / total())) : 0);
  const complete = () => Boolean(stats().complete);
  const hasOwned = () => owned() > 0;
  const [entered, setEntered] = createSignal(prefersReducedMotion() || typeof requestAnimationFrame !== 'function');
  createEffect(
    () => !props.loading && total() > 0,
    (visible) => {
      if (!visible || untrack(entered)) return undefined;
      let raf = requestAnimationFrame(() => {
        raf = 0;
        setEntered(true);
      });
      return () => {
        if (raf) cancelAnimationFrame(raf);
      };
    },
  );

  const animatedOwned = () => (entered() ? owned() : 0);
  const animatedPercent = () => (entered() ? percent() : 0);
  const animatedRatio = () => (entered() ? ratio() : 0);
  const ringOffset = () => RING_CIRCUMFERENCE * (1 - animatedRatio());
  const displayOwned = createAnimatedInt(animatedOwned, 540);
  const displayPercent = createAnimatedInt(animatedPercent, 540);

  const variant = () => (props.variant === 'tile' ? 'tile' : 'bar');
  const isTile = () => variant() === 'tile';
  const breakdown = () => {
    if (!props.signedIn || !hasOwned()) return '';
    const parts = [];
    if (stats().inCollection > 0) parts.push(`${stats().inCollection.toLocaleString()} binder`);
    if (stats().inListings > 0) parts.push(`${stats().inListings.toLocaleString()} listed`);
    return parts.join(' · ');
  };

  return (
    <Show
      when={!props.loading}
      fallback={
        <div class={['set-owned is-loading', { 'is-tile': isTile() }]} aria-hidden="true">
          <span class="set-owned-skel-ring" />
          <span class="set-owned-skel-text" />
          <span class="set-owned-skel-bar" />
        </div>
      }
    >
      <Show when={total() > 0}>
        <div
          class={[
            'set-owned',
            {
              'is-tile': isTile(),
              'is-active': hasOwned(),
              'is-complete': complete(),
              'is-guest': !props.signedIn,
            },
          ]}
          role="status"
          title={props.title}
        >
          <div class="set-owned-row">
            <span class="set-owned-ring" aria-hidden="true">
              <svg viewBox="0 0 26 26" width={isTile() ? '20' : '26'} height={isTile() ? '20' : '26'}>
                <circle
                  class="set-owned-ring-track"
                  cx="13"
                  cy="13"
                  r={RING_RADIUS}
                  fill="none"
                  stroke-width="2.5"
                />
                <circle
                  class="set-owned-ring-arc"
                  cx="13"
                  cy="13"
                  r={RING_RADIUS}
                  fill="none"
                  stroke-width="2.5"
                  stroke-linecap="round"
                  stroke-dasharray={RING_CIRCUMFERENCE}
                  stroke-dashoffset={ringOffset()}
                />
                <Show
                  when={complete()}
                  fallback={<circle class="set-owned-ring-core" cx="13" cy="13" r="2.1" />}
                >
                  <path
                    class="set-owned-ring-check"
                    d="M9.4 13.2 11.9 15.6 16.8 10.6"
                    fill="none"
                    stroke-width="2.1"
                    stroke-linecap="round"
                    stroke-linejoin="round"
                  />
                </Show>
              </svg>
            </span>
            <span class="set-owned-text">
              <strong>{displayOwned().toLocaleString()}</strong>
              {` owned of ${total().toLocaleString()}`}
            </span>
            <Show when={isTile()}>
              <span class="set-owned-pct">{`${displayPercent()}%`}</span>
            </Show>
          </div>
          <span
            class="set-owned-track"
            role="progressbar"
            aria-label="Set completion"
            aria-valuemin={0}
            aria-valuemax={total()}
            aria-valuenow={owned()}
          >
            <span
              class="set-owned-fill"
              style={{ transform: `scaleX(${animatedRatio()})` }}
            />
          </span>
          <Show when={!isTile()}>
            <span class="set-owned-pct">{`${displayPercent()}%`}</span>
          </Show>
          <Show when={breakdown()}>
            <span class="set-owned-split">{breakdown()}</span>
          </Show>
        </div>
      </Show>
    </Show>
  );
}
