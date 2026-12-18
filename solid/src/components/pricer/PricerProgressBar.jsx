import { createEffect, createSignal, Show } from 'solid-js';
import { SILVER_PRICE_PKN } from '@market/silver.js';

function formatElapsed(ms) {
  const s = Math.max(0, Math.floor((Number(ms) || 0) / 1000));
  const m = Math.floor(s / 60);
  const rem = s % 60;
  return m > 0 ? `${m}m ${String(rem).padStart(2, '0')}s` : `${rem}s`;
}

/**
 * CTCMDeals-style animated gold progress bar shown when switching pricer,
 * reading weekly/daily dumps, or fetching missing Cardmarket prices live.
 */
export function PricerProgressBar(props) {
  const [now, setNow] = createSignal(Date.now());
  createEffect(
    () => Boolean(props.progress),
    (active) => {
      if (!active) return undefined;
      setNow(Date.now());
      const id = setInterval(() => setNow(Date.now()), 500);
      return () => clearInterval(id);
    },
  );

  const p = () => props.progress || {};
  const total = () => Number(p().total) || 0;
  const done = () => Math.min(total(), Math.max(0, Number(p().done) || 0));
  const pct = () => {
    if (p().indeterminate || total() <= 0) return 100;
    return Math.max(6, Math.min(100, Math.round((done() / total()) * 100)));
  };
  const elapsed = () => (p().startedAt ? formatElapsed(now() - p().startedAt) : '');

  return (
    <Show when={props.progress}>
      <div class={['pkm-pricer-progress', { 'is-compact': props.compact }]} role="status" aria-live="polite" data-testid="pricer-progress-bar">
        <div class="pkm-progress-head">
          <span class="pkm-progress-label">
            <strong>{p().label || 'Checking prices…'}</strong>
            <Show when={total() > 0}>
              {' '}
              <span class="pkm-progress-count">({done()} / {total()})</span>
            </Show>
          </span>
          <Show when={elapsed()}>
            <span class="pkm-progress-time">{elapsed()}</span>
          </Show>
        </div>
        <div class="pkm-progress-track">
          <div
            class={['pkm-progress-fill', { 'is-indeterminate': p().indeterminate || total() <= 0 }]}
            style={{ width: `${pct()}%` }}
          />
        </div>
        <Show when={p().detail}>
          <p class="pkm-progress-detail">{p().detail}</p>
        </Show>
      </div>
    </Show>
  );
}

/**
 * Silver-only upsell gate for custom pricing strategies, pricing groups,
 * and live on-demand Cardmarket fetching.
 */
export function SilverPricingGate(props) {
  return (
    <Show
      when={!props.compact}
      fallback={(
        <a
          class="sd-pricing-silver-lock"
          href="/profile"
          title="Custom pricing strategies and groups are a Pokoin Silver feature."
          data-testid="silver-pricing-lock"
        >
          Custom prices · Silver only
        </a>
      )}
    >
      <section class="mypokoin-card pkm-silver-gate" data-testid="silver-pricing-gate">
        <span class="pkm-silver-pill">Pokoin Silver</span>
        <h2>Custom pricing is for Silver members</h2>
        <p class="mypokoin-help">
          Create custom pricing strategies, auto-repriced groups, and live Cardmarket offer lookups
          when a card is not yet in the weekly or daily dump. Free accounts continue to use Suggested prices.
        </p>
        <div class="pricer-form-actions">
          <a class="btn" href="/profile">Unlock Silver · {SILVER_PRICE_PKN} PKN</a>
        </div>
      </section>
    </Show>
  );
}

export default PricerProgressBar;
