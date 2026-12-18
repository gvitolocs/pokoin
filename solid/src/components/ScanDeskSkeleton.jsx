import { For, Show } from 'solid-js';
import '@market/scan-desk-skeleton.css';

import {
  isScanDeskPath,
  readSavedRailCollapsed,
  readSavedScanView,
  readSavedScanZoom,
} from './scan-desk-skeleton-helpers.js';

export {
  isScanDeskPath,
  readSavedRailCollapsed,
  readSavedScanView,
  readSavedScanZoom,
};

const TABLE_ROWS = [0, 1, 2, 3];
const GRID_TILES = [0, 1, 2, 3, 4, 5];
const RAIL_SLOTS = [0, 1, 2, 3, 4, 5, 6, 7];

/**
 * Consistent ScanDesk loading skeleton used across RoutePending, RequireSignIn,
 * and initial session/batch hydration so refreshing /inventory/scan never
 * flashes empty states, shifts horizontally on rail mount, or jumps vertically.
 */
export function ScanDeskSkeleton(props) {
  const view = () => (props.view === 'grid' || props.view === 'table' ? props.view : readSavedScanView());
  const zoom = () => props.zoom ?? readSavedScanZoom();
  const railCollapsed = () => readSavedRailCollapsed();

  return (
    <div
      class="page desk scan-desk scan-skel-desk"
      role="status"
      aria-busy="true"
      aria-label="Loading Scan desk"
      data-testid="scan-desk-skeleton"
    >
      <header class="scan-skel-head">
        <div class="scan-skel-head-title">
          <div class="mypokoin-kicker-row">
            <p class="page-kicker">Seller · Scan</p>
            <Show
              when={props.rail}
              fallback={(
                <aside
                  class={['seller-rail', 'is-skeleton', { 'is-collapsed': railCollapsed() }]}
                  aria-hidden="true"
                >
                  <span class="scan-skel-block scan-skel-pill" style={{ width: '2.35rem', height: '2.35rem' }} />
                  <For each={RAIL_SLOTS}>
                    {() => <span class="scan-skel-block scan-skel-rail-item" />}
                  </For>
                </aside>
              )}
            >
              {props.rail}
            </Show>
          </div>
          <h1 class="page-title">Scan cards</h1>
        </div>
        <span class="scan-skel-block scan-skel-pill" style={{ width: '13.5rem', height: '2.15rem' }} aria-hidden="true" />
        <div class="scan-skel-head-actions" aria-hidden="true">
          <span class="scan-skel-block" style={{ width: '8.8rem', height: '2.2rem' }} />
          <span class="scan-skel-block" style={{ width: '2.2rem', height: '2.2rem' }} />
          <span class="scan-skel-block" style={{ width: '5.5rem', height: '2.2rem' }} />
        </div>
      </header>

      <section class="scan-skel-intent" aria-hidden="true">
        <span class="scan-skel-block" style={{ width: '9.5rem', height: '1rem' }} />
        <span class="scan-skel-block" style={{ width: '6.8rem', height: '2.05rem' }} />
        <span class="scan-skel-block" style={{ width: '8.5rem', height: '2.05rem' }} />
      </section>

      <section class="scan-skel-defaults" aria-hidden="true">
        <span class="scan-skel-block" style={{ width: '7.5rem', height: '0.78rem' }} />
        <div class="scan-skel-row-flex">
          <span class="scan-skel-block" style={{ width: '5.5rem', height: '2.05rem' }} />
          <span class="scan-skel-block" style={{ width: '11.5rem', height: '2.05rem' }} />
          <span class="scan-skel-block" style={{ width: '7.2rem', height: '2.05rem' }} />
          <span class="scan-skel-block" style={{ width: '10.2rem', height: '2.05rem' }} />
          <span class="scan-skel-block" style={{ width: '12.5rem', height: '2.05rem', flex: '1 1 11rem' }} />
          <span class="scan-skel-block" style={{ width: '7.2rem', height: '1.6rem' }} />
        </div>
        <div class="scan-skel-row-flex">
          <span class="scan-skel-block" style={{ width: '14.5rem', height: '2.05rem' }} />
          <span class="scan-skel-block" style={{ width: '6.4rem', height: '1.1rem' }} />
        </div>
      </section>

      <div class="scan-skel-add" aria-hidden="true">
        <span class="scan-skel-block" style={{ width: '5rem', height: '0.9rem', 'flex-shrink': 0 }} />
        <span class="scan-skel-block" style={{ width: '100%', height: '2rem' }} />
      </div>

      <div class="scan-skel-toolbar" aria-hidden="true">
        <span class="scan-skel-block" style={{ width: '11rem', height: '1.65rem' }} />
        <span class="scan-skel-block" style={{ width: '6.2rem', height: '1.95rem' }} />
        <span class="scan-skel-block" style={{ width: '4.6rem', height: '1.95rem' }} />
        <span class="scan-skel-block" style={{ width: '6.8rem', height: '1.95rem' }} />
        <div class="scan-skel-toolbar-right">
          <span class="scan-skel-block scan-skel-pill" style={{ width: '4.4rem', height: '1.9rem' }} />
          <span class="scan-skel-block scan-skel-pill" style={{ width: '5.5rem', height: '1.9rem' }} />
          <span class="scan-skel-block scan-skel-pill" style={{ width: '12.5rem', height: '2.05rem' }} />
        </div>
      </div>

      <div class="scan-skel-bulk" aria-hidden="true">
        <span class="scan-skel-block" style={{ width: '6.8rem', height: '1.1rem' }} />
        <span class="scan-skel-block" style={{ width: '5.2rem', height: '1.75rem' }} />
        <span class="scan-skel-block" style={{ width: '5.2rem', height: '1.75rem' }} />
        <span class="scan-skel-block" style={{ width: '5.8rem', height: '1.75rem' }} />
        <span class="scan-skel-block" style={{ width: '7.5rem', height: '1.75rem' }} />
        <div class="scan-skel-bulk-right">
          <span class="scan-skel-block scan-skel-pill" style={{ width: '4.2rem', height: '1.85rem' }} />
          <span class="scan-skel-block scan-skel-pill" style={{ width: '4.4rem', height: '1.85rem' }} />
          <span class="scan-skel-block scan-skel-pill" style={{ width: '4rem', height: '1.85rem' }} />
        </div>
      </div>

      <Show
        when={view() === 'grid'}
        fallback={(
          <div class="scan-skel-table" aria-hidden="true">
            <div class="scan-skel-trow is-head">
              <span class="scan-skel-block is-desktop-only" style={{ width: '1.2rem', height: '0.85rem' }} />
              <span class="scan-skel-block" style={{ width: '3.5rem', height: '0.78rem' }} />
              <span class="scan-skel-block" style={{ width: '2.1rem', height: '0.78rem' }} />
              <span class="scan-skel-block" style={{ width: '2.4rem', height: '0.78rem' }} />
              <span class="scan-skel-block is-desktop-only" style={{ width: '3.4rem', height: '0.78rem' }} />
              <span class="scan-skel-block is-desktop-only" style={{ width: '2.8rem', height: '0.78rem' }} />
              <span class="scan-skel-block is-desktop-only" style={{ width: '4.2rem', height: '0.78rem' }} />
              <span class="scan-skel-block" style={{ width: '1.8rem', height: '0.78rem' }} />
              <span class="scan-skel-block is-desktop-only" style={{ width: '3.8rem', height: '0.78rem' }} />
              <span class="scan-skel-block is-desktop-only" style={{ width: '3rem', height: '0.78rem' }} />
              <span class="scan-skel-block" style={{ width: '1.2rem', height: '0.78rem' }} />
            </div>
            <For each={TABLE_ROWS}>
              {() => (
                <div class="scan-skel-trow">
                  <span class="scan-skel-block is-desktop-only" style={{ width: '1.5rem', height: '1.1rem' }} />
                  <div class="scan-skel-card-cell">
                    <span class="scan-skel-block" style={{ width: '2.35rem', height: '3.25rem', 'border-radius': '5px', 'flex-shrink': 0 }} />
                    <div class="scan-skel-card-lines">
                      <span class="scan-skel-block" style={{ width: '58%', height: '0.95rem' }} />
                      <span class="scan-skel-block" style={{ width: '74%', height: '0.8rem' }} />
                    </div>
                  </div>
                  <span class="scan-skel-block scan-skel-pill" style={{ width: '1.65rem', height: '1.65rem' }} />
                  <span class="scan-skel-block" style={{ width: '2.2rem', height: '1.5rem' }} />
                  <span class="scan-skel-block is-desktop-only" style={{ width: '5.5rem', height: '1.5rem' }} />
                  <span class="scan-skel-block is-desktop-only" style={{ width: '4.8rem', height: '1.5rem' }} />
                  <span class="scan-skel-block is-desktop-only" style={{ width: '6.8rem', height: '1.5rem' }} />
                  <span class="scan-skel-block" style={{ width: '1.4rem', height: '1.2rem' }} />
                  <span class="scan-skel-block is-desktop-only" style={{ width: '4.6rem', height: '1.8rem' }} />
                  <span class="scan-skel-block is-desktop-only" style={{ width: '4.2rem', height: '1.2rem' }} />
                  <span class="scan-skel-block" style={{ width: '1.4rem', height: '1.4rem' }} />
                </div>
              )}
            </For>
          </div>
        )}
      >
        <div class="scan-skel-grid" data-zoom={zoom()} aria-hidden="true">
          <For each={GRID_TILES}>
            {() => (
              <div class="scan-skel-tile">
                <span class="scan-skel-block scan-skel-tile-art" />
                <span class="scan-skel-block" style={{ width: '75%', height: '0.95rem' }} />
                <span class="scan-skel-block" style={{ width: '52%', height: '0.8rem' }} />
                <div class="scan-skel-row-flex">
                  <span class="scan-skel-block" style={{ width: '2.5rem', height: '1.45rem' }} />
                  <span class="scan-skel-block scan-skel-pill" style={{ width: '1.6rem', height: '1.45rem' }} />
                  <span class="scan-skel-block" style={{ width: '4.5rem', height: '1.45rem', 'margin-left': 'auto' }} />
                </div>
              </div>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

export default ScanDeskSkeleton;
