import { For, Show } from 'solid-js';
import '@market/scan-desk-skeleton.css';
import {
  isPowerToolsPath,
  isSellerDeskPath,
  readSavedRailCollapsed,
} from './seller-desk-skeleton-helpers.js';

export { isPowerToolsPath, isSellerDeskPath, readSavedRailCollapsed };

const RAIL_SLOTS = [0, 1, 2, 3, 4, 5, 6, 7];
const STAT_SLOTS = [0, 1, 2, 3];
const ROW_SLOTS = [0, 1, 2, 3, 4, 5];

/**
 * Stable loading skeleton for all `<StockNav />` seller workspaces (`/mypokoin/*`,
 * `/sales`, `/orders`, `/bought`, `/stock`). Mounts the `.seller-rail.is-skeleton`
 * immediately so `body:has(.seller-rail)` reserves the exact 252px/68px sidebar
 * width from t = 0ms (preventing horizontal CLS) and reserves full viewport height
 * (preventing the footer from flashing near the top).
 */
export default function SellerDeskSkeleton(props) {
  const railCollapsed = () => readSavedRailCollapsed();
  const powerTool = () => isPowerToolsPath(props.pathname);

  return (
    <div
      class="page desk pt-page seller-skel-desk"
      role="status"
      aria-busy="true"
      aria-label="Loading seller workspace"
      data-testid="seller-desk-skeleton"
    >
      <aside
        class={['seller-rail', 'is-skeleton', { 'is-collapsed': railCollapsed() }]}
        aria-hidden="true"
      >
        <span class="scan-skel-block scan-skel-pill" style={{ width: '2.35rem', height: '2.35rem' }} />
        <For each={RAIL_SLOTS}>
          {() => <span class="scan-skel-block scan-skel-rail-item" />}
        </For>
      </aside>

      <header class="seller-skel-head" aria-hidden="true">
        <div class="seller-skel-head-copy">
          <span class="scan-skel-block" style={{ width: '6rem', height: '0.75rem' }} />
          <span class="scan-skel-block" style={{ width: '13rem', height: '1.65rem' }} />
          <span class="scan-skel-block" style={{ width: '24rem', 'max-width': '100%', height: '0.88rem' }} />
        </div>
        <div class="seller-skel-head-actions">
          <span class="scan-skel-block" style={{ width: '7.5rem', height: '2.25rem' }} />
          <span class="scan-skel-block" style={{ width: '7.5rem', height: '2.25rem' }} />
        </div>
      </header>

      <Show when={powerTool()}>
        <div class="seller-skel-stats" aria-hidden="true">
          <For each={STAT_SLOTS}>
            {() => (
              <div class="seller-skel-stat">
                <span class="scan-skel-block" style={{ width: '6.5rem', height: '1.55rem' }} />
                <span class="scan-skel-block" style={{ width: '8rem', height: '0.72rem' }} />
                <span class="scan-skel-block" style={{ width: '10rem', height: '0.72rem' }} />
              </div>
            )}
          </For>
        </div>
      </Show>

      <section class="seller-skel-panel" aria-hidden="true">
        <div class="seller-skel-panel-head">
          <span class="scan-skel-block" style={{ width: '12rem', height: '1rem' }} />
          <span class="scan-skel-block" style={{ width: '16rem', 'max-width': '100%', height: '0.8rem' }} />
        </div>
        <div class="seller-skel-rows">
          <For each={ROW_SLOTS}>
            {() => (
              <div class="seller-skel-row">
                <span class="scan-skel-block" style={{ width: '2.1rem', height: '2.9rem', 'border-radius': '5px', 'flex-shrink': 0 }} />
                <div class="seller-skel-row-copy">
                  <span class="scan-skel-block" style={{ width: '42%', height: '0.92rem' }} />
                  <span class="scan-skel-block" style={{ width: '28%', height: '0.76rem' }} />
                </div>
                <span class="scan-skel-block" style={{ width: '5rem', height: '1.15rem', 'margin-left': 'auto' }} />
              </div>
            )}
          </For>
        </div>
      </section>
    </div>
  );
}
