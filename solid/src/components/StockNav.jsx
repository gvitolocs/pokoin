import { createEffect, createSignal, For, Show } from 'solid-js';
import { Portal } from '@solidjs/web';
import { useLocation } from '@solidjs/router';
import { fetchCardTraderStatus } from '@market/api.js';
import { getBearer, signedIn } from '../stores/auth.js';

const RAIL_STORAGE_KEY = 'pokoin.sellerRailCollapsed';
const ROADMAP_STORAGE_KEY = 'pokoin.sellerRailRoadmapOpen';

function readBool(key, fallback) {
  try {
    const raw = globalThis.localStorage?.getItem(key);
    if (raw === '1' || raw === 'true') return true;
    if (raw === '0' || raw === 'false') return false;
  } catch (_) { /* private mode */ }
  return fallback;
}

function writeBool(key, val) {
  try {
    globalThis.localStorage?.setItem(key, val ? '1' : '0');
  } catch (_) { /* private mode */ }
}

const WORKSPACE_ITEMS = [
  {
    to: '/dashboard/scan',
    label: 'Scan & List',
    end: false,
    match: (path) => /(?:^|\/)(?:dashboard|inventory)\/scan(?:\/|$)/.test(path),
    accent: 'gold',
    svg: () => (
      <>
        <path d="M4 8V6a2 2 0 0 1 2-2h2M16 4h2a2 2 0 0 1 2 2v2M20 16v2a2 2 0 0 1-2 2h-2M8 20H6a2 2 0 0 1-2-2v-2" />
        <rect x="8" y="6.5" width="8" height="11" rx="1.4" class="rail-icon-fill" />
        <path d="M10.5 11h3M10.5 13.8h2" />
      </>
    ),
  },
  {
    to: '/mypokoin',
    label: 'Listings',
    end: true,
    svg: () => (
      <>
        <rect x="3.5" y="4" width="7" height="7" rx="1.6" class="rail-icon-fill" />
        <rect x="13.5" y="4" width="7" height="7" rx="1.6" />
        <rect x="3.5" y="13.5" width="7" height="7" rx="1.6" />
        <rect x="13.5" y="13.5" width="7" height="7" rx="1.6" class="rail-icon-fill" />
      </>
    ),
  },
  {
    to: '/mypokoin/collection',
    label: 'Collection',
    end: true,
    svg: () => (
      <>
        <path d="M6 4h10a2 2 0 0 1 2 2v14l-7-3.2L4 20V6a2 2 0 0 1 2-2z" class="rail-icon-fill" />
        <path d="M8.5 9.5h5M8.5 12.5h3.5" />
      </>
    ),
  },
  {
    to: '/mypokoin/pricer',
    label: 'Pricer & Bot',
    end: true,
    accent: 'indigo',
    svg: () => (
      <>
        <path d="M3.5 12.2 11.2 4.5H19a1.5 1.5 0 0 1 1.5 1.5v7.8l-7.7 7.7a1.6 1.6 0 0 1-2.26 0L3.5 14.46a1.6 1.6 0 0 1 0-2.26z" class="rail-icon-fill" />
        <circle cx="15.75" cy="8.75" r="1.25" fill="currentColor" stroke="none" />
      </>
    ),
  },
  {
    to: '/mypokoin/spreadsheet',
    label: 'Spreadsheet',
    end: true,
    svg: () => (
      <>
        <rect x="3.5" y="4" width="17" height="16" rx="2" class="rail-icon-fill" />
        <path d="M3.5 9.2h17M3.5 14.4h17M9.5 4v16" />
      </>
    ),
  },
];

const OPS_ITEMS = [
  {
    to: '/sales',
    label: 'Sold history',
    svg: () => (
      <>
        <path d="M5 3.5h14v17l-2.5-1.6-2.5 1.6-2-1.6-2 1.6-2.5-1.6L5 20.5z" class="rail-icon-fill" />
        <path d="m8.8 11.8 2.2 2.2 4.4-4.6" />
      </>
    ),
  },
  {
    to: '/bought',
    label: 'Buy history',
    svg: () => (
      <>
        <path d="M6 8h12l-1.2 11.2a1.8 1.8 0 0 1-1.8 1.6H9a1.8 1.8 0 0 1-1.8-1.6z" class="rail-icon-fill" />
        <path d="M9 8V6a3 3 0 0 1 6 0v2" />
      </>
    ),
  },
  {
    to: '/mypokoin/zero',
    label: 'CardTrader Zero',
    end: true,
    account: 'zero',
    accent: 'ct',
    svg: () => (
      <>
        <path d="M4 8.5 12 4l8 4.5v7.5L12 20.5 4 16z" class="rail-icon-fill" />
        <path d="M12 4v8.5m0 0 8-4m-8 4-8-4M12 12.5v8" />
      </>
    ),
  },
  {
    to: '/mypokoin/1dr',
    label: 'CardTrader 1-DR',
    end: true,
    account: '1dr',
    accent: 'ct',
    svg: () => (
      <>
        <circle cx="12" cy="12" r="8.5" class="rail-icon-fill" />
        <path d="M12 7.5v4.8l3.2 2" />
      </>
    ),
  },
  {
    to: '/mypokoin/picked',
    label: 'Picked',
    end: true,
    svg: () => (
      <>
        <rect x="5" y="5" width="14" height="15.5" rx="2" class="rail-icon-fill" />
        <path d="M9 3.5h6v3H9zM8.8 13l2.2 2.2 4.4-4.5" />
      </>
    ),
  },
  {
    to: '/mypokoin/import',
    label: 'Exports',
    end: true,
    svg: () => (
      <>
        <path d="M7 18.5h10.5a4 4 0 0 0 .7-7.9A5.5 5.5 0 0 0 7.4 9a3.8 3.8 0 0 0-.4 9.5z" class="rail-icon-fill" />
        <path d="M12 11v6m0 0-2.5-2.5M12 17l2.5-2.5" />
      </>
    ),
  },
  {
    to: '/inventory/sync-review',
    label: 'CT ↔ Power Tools',
    svg: () => (
      <>
        <path d="M4.5 8.5h13.5m0 0-3.2-3.2M18 8.5l-3.2 3.2" />
        <path d="M19.5 15.5H6m0 0 3.2-3.2M6 15.5l3.2 3.2" />
      </>
    ),
  },
  {
    to: '/mypokoin/settings',
    label: 'Settings',
    svg: () => (
      <>
        <circle cx="12" cy="12" r="3.2" class="rail-icon-fill" />
        <path d="M12 3.5v2.2M12 18.3v2.2M3.5 12h2.2M18.3 12h2.2M6.1 6.1l1.6 1.6M16.3 16.3l1.6 1.6M17.9 6.1l-1.6 1.6M7.7 16.3l-1.6 1.6" />
      </>
    ),
  },
];

const MISSING_POWERTOOLS = [
  {
    id: 'bulk-expansion',
    label: 'By-Expansion Bulk',
    shortTag: 'Soon',
    summary: 'Add sorted piles by expansion, list an entire set in bulk, or import CSV/Excel with failed-row recovery and an "already in stock" badge.',
    bullets: [
      'By-Expansion fast intake with instant card-number jump',
      'Bulk expansion listing + multi-tab open batches',
      'CSV / Excel file importer with per-row validation',
      'Inline badge showing copies already live in your stock',
    ],
    closestLabel: 'Open Scan & List',
    closestHref: '/dashboard/scan',
    svg: () => (
      <>
        <rect x="4" y="6" width="12" height="14" rx="2" class="rail-icon-fill" />
        <path d="M8 4h10a2 2 0 0 1 2 2v12" />
        <path d="M10 10.5v5M7.5 13h5" />
      </>
    ),
  },
  {
    id: 'bulk-edit-stock',
    label: 'Bulk Edit Stock',
    shortTag: 'Soon',
    summary: 'Edit condition, location, comments, quantity, status, or delete across dozens of selected MyPokoin listings in one pass.',
    bullets: [
      'Bulk set condition, language, and storage location',
      'Bulk set, append, or clear seller comments + comment search',
      'Bulk quantity adjustment, pause/resume, and safe delete',
      'Condition range filter & expansion filter on live stock',
    ],
    closestLabel: 'Open Listings',
    closestHref: '/mypokoin',
    svg: () => (
      <>
        <path d="M4 7h10M18 7h2M4 12h4M12 12h8M4 17h12M20 17h0" />
        <circle cx="16" cy="7" r="2" class="rail-icon-fill" />
        <circle cx="10" cy="12" r="2" class="rail-icon-fill" />
        <circle cx="18" cy="17" r="2" class="rail-icon-fill" />
      </>
    ),
  },
  {
    id: 'rarity-floors',
    label: 'Rarity Floors',
    shortTag: 'Soon',
    summary: 'Per-rarity minimum price matrix and named competitor filter profiles so auto-pricing stays sharp and protected.',
    bullets: [
      'Minimum price floor per rarity (Common, Holo, Ultra, Secret…)',
      'Named competitor profiles (country, rating, pro/private, min qty)',
      'Nightly pricing run history & failed-pricing diagnostics',
      'One-shot stock repricing without creating a group first',
    ],
    closestLabel: 'Open Pricer & Bot',
    closestHref: '/mypokoin/pricer',
    svg: () => (
      <>
        <path d="M12 3.5 5 6.3v5.4c0 4.5 3 7.8 7 9.3 4-1.5 7-4.8 7-9.3V6.3z" class="rail-icon-fill" />
        <path d="M8.5 13.8h7M12 9.5v4.3" />
      </>
    ),
  },
  {
    id: 'fulfilment-flow',
    label: 'Fulfilment Pipeline',
    shortTag: 'Soon',
    summary: 'Unified 4-stage order handling (Fulfilment Center → Manage Picking Lists → Pick Articles → Package, Label, Ship) across every channel.',
    bullets: [
      'Batch multi-order picking lists sorted by box/binder slot',
      'Dedicated Pick Articles view with missing/issue tracking',
      'Packing, label printing, and batch mark-shipped workflow',
    ],
    closestLabel: 'Open CardTrader Zero',
    closestHref: '/mypokoin/zero',
    svg: () => (
      <>
        <path d="M3.5 7h11v9.5h-11z" class="rail-icon-fill" />
        <path d="M14.5 10h3.8l2.2 2.8v3.7h-6" />
        <circle cx="7.5" cy="17.5" r="1.8" />
        <circle cx="17.5" cy="17.5" r="1.8" />
      </>
    ),
  },
  {
    id: 'cancelled-relist',
    label: 'Cancelled Relisting',
    shortTag: 'Soon',
    summary: 'Dedicated queue of items from cancelled orders to restock back to their default location across all connected channels in one click.',
    bullets: [
      'Automatic intake of items from cancelled orders',
      'One-click Relist Selected back to default box/location',
      'Cross-channel sync or permanent discard for damaged cards',
    ],
    closestLabel: 'Open Sold History',
    closestHref: '/sales',
    svg: () => (
      <>
        <path d="M4.5 11.5a7.5 7.5 0 1 1 2.2 5.4" />
        <path d="M4.5 7v4.5H9" />
        <rect x="9.5" y="9" width="5" height="6.5" rx="1" class="rail-icon-fill" />
      </>
    ),
  },
  {
    id: 'sync-transactions',
    label: 'Sync & Jobs',
    shortTag: 'Soon',
    summary: 'Live channel sync ledger (Quantity, Price, and Reservation events) with an "Only failed" filter and background job monitor.',
    bullets: [
      'Separate Quantity, Price, and Reservation sync tables',
      'Filter by date range, expansion, channel, and "Only failed"',
      'Live progress queue for ongoing syncs, exports, and reprices',
    ],
    closestLabel: 'Open CT ↔ Power Tools',
    closestHref: '/inventory/sync-review',
    svg: () => (
      <>
        <rect x="3.5" y="4.5" width="17" height="15" rx="2.2" class="rail-icon-fill" />
        <path d="M6.5 13h2.8l1.7-4 2.2 6 1.6-2h2.7" />
      </>
    ),
  },
  {
    id: 'purchases-tax',
    label: 'Purchases & Tax',
    shortTag: 'Soon',
    summary: 'Record shop purchases with cost basis, enable VAT / Margin Taxation Scheme, and export accountant-ready tax & order spreadsheets.',
    bullets: [
      'Purchase ledger with seller details, cost basis, and item allocation',
      'Margin Taxation Scheme tracking for resold singles',
      'One-click Orders, Inventory, Catalog, and Tax CSV exports',
    ],
    closestLabel: 'Open Exports',
    closestHref: '/mypokoin/import',
    svg: () => (
      <>
        <path d="M4 9.5 12 4.5l8 5" />
        <path d="M5.5 10v8M10 10v8M14 10v8M18.5 10v8M3.5 19.5h17" />
        <rect x="5.5" y="10" width="13" height="8" class="rail-icon-fill" stroke="none" />
      </>
    ),
  },
];

let cachedOneDayReady;

function accountIsOneDayReady(data) {
  const meta = data?.status?.metadata;
  const mode = data?.sync?.summary?.mode;
  return meta?.oneDayReady === true || mode === 'one_day_ready';
}

function RailSvg(props) {
  return (
    <svg
      class="seller-rail-svg"
      viewBox="0 0 24 24"
      width="18"
      height="18"
      fill="none"
      stroke="currentColor"
      stroke-width="1.75"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      {props.children}
    </svg>
  );
}

/** Shared Seller Desk header, metrics, collapsible PowerTools-inspired sidebar rail, and mobile drawer. */
export default function StockNav(props) {
  const location = useLocation();
  const [oneDayReady, setOneDayReady] = createSignal(cachedOneDayReady);
  const [collapsed, setCollapsed] = createSignal(readBool(RAIL_STORAGE_KEY, false));
  const [roadmapOpen, setRoadmapOpen] = createSignal(readBool(ROADMAP_STORAGE_KEY, true));
  const [drawerOpen, setDrawerOpen] = createSignal(false);
  const [previewItem, setPreviewItem] = createSignal(null);

  createEffect(signedIn, (on) => {
    if (!on) return undefined;
    if (cachedOneDayReady !== undefined) {
      setOneDayReady(cachedOneDayReady);
      return undefined;
    }
    let cancelled = false;
    getBearer()
      .then((token) => fetchCardTraderStatus(token))
      .then((data) => {
        cachedOneDayReady = accountIsOneDayReady(data);
        if (!cancelled) setOneDayReady(cachedOneDayReady);
      })
      .catch(() => {
        cachedOneDayReady = false;
        if (!cancelled) setOneDayReady(false);
      });
    return () => {
      cancelled = true;
    };
  });

  createEffect(
    () => drawerOpen() || Boolean(previewItem()),
    (anyOpen) => {
      if (!anyOpen) return undefined;
      const onKey = (event) => {
        if (event.key !== 'Escape') return;
        if (previewItem()) setPreviewItem(null);
        else if (drawerOpen()) setDrawerOpen(false);
      };
      window.addEventListener('keydown', onKey);
      return () => window.removeEventListener('keydown', onKey);
    },
  );

  createEffect(() => location.pathname, () => { setDrawerOpen(false); });

  const filterAccount = (items) => items.filter((tab) => {
    if (tab.account === '1dr') return oneDayReady() === true;
    if (tab.account === 'zero') return oneDayReady() === false;
    return true;
  });

  const workspaceItems = () => filterAccount(WORKSPACE_ITEMS);
  const opsItems = () => filterAccount(OPS_ITEMS);
  const allLiveTabs = () => [...workspaceItems().filter((t) => t.to !== '/dashboard/scan'), ...opsItems()];

  const active = (tab) => {
    const path = location.pathname.replace(/\/+$/, '') || '/';
    if (typeof tab.match === 'function') return tab.match(path);
    return path === tab.to || (!tab.end && path.startsWith(`${tab.to}/`));
  };
  const isItemActive = (tab) => active(tab) || Boolean(props.forceActive && tab.label === props.forceActive);
  const hrefFor = (to) => (location.search?.includes('mypokoinPreview') ? `${to}${location.search}` : to);
  const lede = () => props.lede || 'Your listings, collection, and sales.';

  function toggleCollapsed() {
    const next = !collapsed();
    setCollapsed(next);
    writeBool(RAIL_STORAGE_KEY, next);
  }

  function toggleRoadmap() {
    const next = !roadmapOpen();
    setRoadmapOpen(next);
    writeBool(ROADMAP_STORAGE_KEY, next);
  }

  function renderNavBody(inDrawer = false) {
    const compact = () => !inDrawer && collapsed();
    return (
      <>
        <div class="seller-rail-head">
          <span class="seller-rail-brand">
            <span class="seller-rail-dot" aria-hidden="true" />
            <span class="seller-rail-brand-txt">
              <strong>Seller Desk</strong>
              <small>MyPokoin Suite</small>
            </span>
          </span>
          <Show
            when={!inDrawer}
            fallback={(
              <button type="button" class="seller-rail-toggle" aria-label="Close seller menu" onClick={() => setDrawerOpen(false)}>
                <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round">
                  <path d="M6 6l12 12M18 6 6 18" />
                </svg>
              </button>
            )}
          >
            <button
              type="button"
              class="seller-rail-toggle"
              aria-label={compact() ? 'Expand seller sidebar' : 'Collapse seller sidebar'}
              title={compact() ? 'Expand sidebar' : 'Collapse to icon rail'}
              aria-expanded={String(!compact())}
              onClick={toggleCollapsed}
            >
              <svg class="seller-rail-chev" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <path d="M15 6l-6 6 6 6" />
              </svg>
            </button>
          </Show>
        </div>

        <div class="seller-rail-scroll">
          <div class="seller-rail-group">
            <span class="seller-rail-cap">Workspace</span>
            <For each={workspaceItems()}>
              {(item) => (
                <a
                  href={hrefFor(item.to)}
                  class={['seller-rail-item', item.accent ? `is-${item.accent}` : '', { on: isItemActive(item) }]}
                  aria-current={isItemActive(item) ? 'page' : undefined}
                  onClick={() => { if (inDrawer) setDrawerOpen(false); }}
                >
                  <span class="seller-rail-icon"><RailSvg>{item.svg()}</RailSvg></span>
                  <span class="seller-rail-label">{item.label}</span>
                  <span class="seller-rail-tip" role="tooltip">{item.label}</span>
                </a>
              )}
            </For>
          </div>

          <div class="seller-rail-group">
            <span class="seller-rail-cap">Orders &amp; Sync</span>
            <For each={opsItems()}>
              {(item) => (
                <a
                  href={hrefFor(item.to)}
                  class={['seller-rail-item', item.accent ? `is-${item.accent}` : '', { on: isItemActive(item) }]}
                  aria-current={isItemActive(item) ? 'page' : undefined}
                  onClick={() => { if (inDrawer) setDrawerOpen(false); }}
                >
                  <span class="seller-rail-icon"><RailSvg>{item.svg()}</RailSvg></span>
                  <span class="seller-rail-label">{item.label}</span>
                  <span class="seller-rail-tip" role="tooltip">{item.label}</span>
                </a>
              )}
            </For>
          </div>

          <div class={['seller-rail-group', 'is-roadmap', { 'is-open': roadmapOpen() || compact() }]}>
            <button
              type="button"
              class="seller-rail-cap-btn"
              aria-expanded={String(roadmapOpen())}
              onClick={toggleRoadmap}
              title="PowerTools roadmap modules"
            >
              <span>Power Tools · Missing</span>
              <span class="seller-rail-count">{MISSING_POWERTOOLS.length}</span>
              <svg class="seller-rail-acc-chev" viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <path d="m6 9 6 6 6-6" />
              </svg>
            </button>
            <div class="seller-rail-acc-body">
              <div class="seller-rail-acc-inner">
                <For each={MISSING_POWERTOOLS}>
                  {(feat) => (
                    <button
                      type="button"
                      class={['seller-rail-item', 'is-soon', { on: previewItem()?.id === feat.id }]}
                      onClick={() => {
                        if (inDrawer) setDrawerOpen(false);
                        setPreviewItem(feat);
                      }}
                    >
                      <span class="seller-rail-icon"><RailSvg>{feat.svg()}</RailSvg></span>
                      <span class="seller-rail-label">{feat.label}</span>
                      <span class="seller-rail-badge">{feat.shortTag}</span>
                      <span class="seller-rail-tip" role="tooltip">{feat.label} · {feat.shortTag}</span>
                    </button>
                  )}
                </For>
              </div>
            </div>
          </div>
        </div>
      </>
    );
  }

  const renderDrawerTrigger = () => (
    <button
      type="button"
      class="seller-drawer-trigger"
      aria-label="Open Seller & Power Tools menu"
      aria-expanded={String(drawerOpen())}
      onClick={() => setDrawerOpen(true)}
    >
      <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <rect x="3" y="4" width="18" height="16" rx="2.5" />
        <path d="M9 4v16" />
      </svg>
      <span>Menu</span>
      <span class="seller-drawer-pill">+{MISSING_POWERTOOLS.length}</span>
    </button>
  );

  const renderPortals = () => (
    <>
      <Portal mount={document.body}>
        <div
          class={['seller-drawer-scrim', { 'is-open': drawerOpen() }]}
          aria-hidden={String(!drawerOpen())}
          onClick={(event) => {
            if (event.target === event.currentTarget) setDrawerOpen(false);
          }}
        >
          <aside class={['seller-drawer-panel', { 'is-open': drawerOpen() }]} aria-label="Seller workspace menu">
            {renderNavBody(true)}
          </aside>
        </div>
      </Portal>

      <Show when={previewItem()}>
        {(feat) => (
          <Portal mount={document.body}>
            <div
              class="seller-soon-scrim"
              role="presentation"
              onClick={(event) => {
                if (event.target === event.currentTarget) setPreviewItem(null);
              }}
            >
              <div class="seller-soon-modal" role="dialog" aria-modal="true" aria-labelledby="seller-soon-title">
                <div class="seller-soon-head">
                  <span class="seller-soon-icon"><RailSvg>{feat().svg()}</RailSvg></span>
                  <div class="seller-soon-titles">
                    <span class="seller-soon-kicker">Power Tools Parity · Planned</span>
                    <h2 id="seller-soon-title">{feat().label}</h2>
                  </div>
                  <button type="button" class="seller-rail-toggle" aria-label="Close preview" onClick={() => setPreviewItem(null)}>
                    <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round">
                      <path d="M6 6l12 12M18 6 6 18" />
                    </svg>
                  </button>
                </div>
                <p class="seller-soon-desc">{feat().summary}</p>
                <ul class="seller-soon-list">
                  <For each={feat().bullets}>
                    {(line) => (
                      <li>
                        <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                          <path d="m5 12.5 4.2 4.2L19 7" />
                        </svg>
                        <span>{line}</span>
                      </li>
                    )}
                  </For>
                </ul>
                <div class="seller-soon-foot">
                  <button type="button" class="btn ghost" onClick={() => setPreviewItem(null)}>Close</button>
                  <a
                    class="btn seller-soon-cta"
                    href={hrefFor(feat().closestHref)}
                    onClick={() => setPreviewItem(null)}
                  >
                    {feat().closestLabel} →
                  </a>
                </div>
              </div>
            </div>
          </Portal>
        )}
      </Show>
    </>
  );

  if (props.railOnly) {
    return (
      <>
        <aside
          class={['seller-rail', { 'is-collapsed': collapsed() }]}
          aria-label="Seller workspace sidebar"
        >
          {renderNavBody(false)}
        </aside>
        {renderDrawerTrigger()}
        {renderPortals()}
      </>
    );
  }

  return (
    <div class="mypokoin mypokoin-shell">
      <aside
        class={['seller-rail', { 'is-collapsed': collapsed() }]}
        aria-label="Seller workspace sidebar"
      >
        {renderNavBody(false)}
      </aside>

      <header class="mypokoin-head">
        <div class="mypokoin-copy">
          <div class="mypokoin-kicker-row">
            <p class="page-kicker">Seller</p>
            {renderDrawerTrigger()}
          </div>
          <h1 class="page-title">{props.title || 'MyPokoin'}</h1>
          <p class="page-lede">{lede()}</p>
        </div>
        <Show when={props.children}>
          <div class="page-actions mypokoin-actions">{props.children}</div>
        </Show>
      </header>

      <Show when={props.metrics?.length}>
        <div class="mypokoin-metrics">
          <For each={props.metrics} keyed={(metric) => metric.label}>
            {(metric) => (
              <div class="mypokoin-metric">
                <strong>{metric().value}</strong>
                <span>{metric().label}</span>
                <Show when={metric().hint}><small>{metric().hint}</small></Show>
              </div>
            )}
          </For>
        </div>
      </Show>

      <nav class="stock-nav" aria-label="MyPokoin">
        <For each={allLiveTabs()}>
          {(tab) => (
            <a
              href={hrefFor(tab.to)}
              class={{ on: isItemActive(tab) }}
              aria-current={isItemActive(tab) ? 'page' : undefined}
            >
              <RailSvg>{tab.svg()}</RailSvg>
              {tab.label}
            </a>
          )}
        </For>
      </nav>

      {renderPortals()}
    </div>
  );
}
