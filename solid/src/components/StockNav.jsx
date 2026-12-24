import { createEffect, createSignal, For, Show } from 'solid-js';
import { Portal } from '@solidjs/web';
import { useLocation } from '@solidjs/router';
import { fetchCardTraderStatus } from '@market/api.js';
import { accountHeading } from '@market/auth-session.js';
import { APP } from '@market/punchouts.js';
import { accountProfile, accountSilver } from '../stores/account.js';
import { authUser, getBearer, signedIn } from '../stores/auth.js';
import { authSession } from '../stores/session.js';
import Avatar from './Avatar.jsx';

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
    to: '/mypokoin/safe',
    label: 'Trade Safe',
    end: true,
    accent: 'gold',
    svg: () => (
      <>
        <rect x="4" y="4.5" width="16" height="15" rx="2.5" class="rail-icon-fill" />
        <circle cx="12" cy="12" r="3.2" />
        <path d="M12 8.8v1.2M12 14v1.2M8.8 12h1.2M14 12h1.2" />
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

const POWERTOOLS_ITEMS = [
  {
    to: '/mypokoin/expansion-bulk',
    label: 'By-Expansion Bulk',
    end: true,
    accent: 'gold',
    svg: () => (
      <>
        <rect x="4" y="4" width="13" height="16" rx="2" class="rail-icon-fill" />
        <path d="M9 12h4M11 10v4" />
        <path d="M17 7h1.5A1.5 1.5 0 0 1 20 8.5v10a1.5 1.5 0 0 1-1.5 1.5H10" />
      </>
    ),
  },
  {
    to: '/mypokoin/bulk-edit',
    label: 'Bulk Edit Stock',
    end: true,
    svg: () => (
      <>
        <path d="M4 6h16M4 12h16M4 18h16" />
        <circle cx="9" cy="6" r="2" fill="var(--bg, #0d0c11)" />
        <circle cx="15" cy="12" r="2" fill="var(--bg, #0d0c11)" />
        <circle cx="11" cy="18" r="2" fill="var(--bg, #0d0c11)" />
      </>
    ),
  },
  {
    to: '/mypokoin/rarity-floors',
    label: 'Rarity Floors',
    end: true,
    accent: 'indigo',
    svg: () => (
      <>
        <path d="M12 3l7 3v5c0 4.5-3 8.2-7 9.7-4-1.5-7-5.2-7-9.7V6l7-3z" class="rail-icon-fill" />
        <path d="M9 14h6M12 9v5" />
      </>
    ),
  },
  {
    to: '/mypokoin/fulfilment',
    label: 'Fulfilment Pipeline',
    end: true,
    accent: 'cyan',
    svg: () => (
      <>
        <rect x="3" y="6" width="11" height="9" rx="1.5" class="rail-icon-fill" />
        <path d="M14 9h4l3 3v3h-7V9z" />
        <circle cx="7.5" cy="17.5" r="1.8" />
        <circle cx="17.5" cy="17.5" r="1.8" />
      </>
    ),
  },
  {
    to: '/mypokoin/relist',
    label: 'Cancelled Relisting',
    end: true,
    svg: () => (
      <>
        <path d="M3 12a9 9 0 1 0 3-6.7L3 8" />
        <path d="M3 3v5h5" />
        <path d="M12 8v4l2.5 1.5" />
      </>
    ),
  },
  {
    to: '/mypokoin/jobs',
    label: 'Sync & Jobs',
    end: true,
    svg: () => (
      <>
        <rect x="3.5" y="4.5" width="17" height="15" rx="2.2" class="rail-icon-fill" />
        <path d="M6.5 12h2.5l1.8-3.5 2.4 7 1.8-3.5h2.5" />
      </>
    ),
  },
  {
    to: '/mypokoin/tax',
    label: 'Purchases & Tax',
    end: true,
    svg: () => (
      <>
        <path d="M4 10h16M6 10v7M10 10v7M14 10v7M18 10v7M3 19h18M12 4l8 4H4l8-4z" />
      </>
    ),
  },
];

let cachedOneDayReady;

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
  const [railTip, setRailTip] = createSignal(null);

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
        cachedOneDayReady = data?.status?.connected === true && data?.status?.metadata?.oneDayReady === true;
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

  createEffect(() => location.pathname, () => {
    setDrawerOpen(false);
    setRailTip(null);
  });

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

  const profile = () => accountProfile();
  const user = () => authUser();
  const username = () => String(profile()?.username || authSession()?.username || '').trim().replace(/^@/, '');
  const accountName = () => {
    const raw = accountHeading(user(), profile());
    if (raw && raw !== 'Collector') return raw;
    return username() || (signedIn() ? 'Your account' : 'Seller Desk');
  };
  const accountHandle = () => {
    const uname = username();
    const silver = accountSilver();
    if (uname) return silver ? `@${uname} · Silver` : `@${uname}`;
    const email = String(user()?.email || '').trim();
    if (email && email !== accountName()) return silver ? `${email} · Silver` : email;
    return silver ? 'Profile & settings · Silver' : 'Profile & settings';
  };
  const isProfileActive = () => {
    const path = location.pathname.replace(/\/+$/, '') || '/';
    return path === APP.profile || path.startsWith(`${APP.profile}/`);
  };

  function toggleCollapsed() {
    const next = !collapsed();
    setCollapsed(next);
    setRailTip(null);
    writeBool(RAIL_STORAGE_KEY, next);
  }

  function showRailTip(label, event) {
    if (!collapsed()) return;
    const rect = event.currentTarget?.getBoundingClientRect?.();
    if (!rect) return;
    setRailTip({
      label,
      top: Math.round(rect.top + rect.height / 2),
      left: Math.round(rect.right + 10),
    });
  }

  function hideRailTip() {
    setRailTip(null);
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
          <a
            href={hrefFor(APP.profile)}
            class={['seller-rail-brand', 'seller-rail-account', { on: isProfileActive() }]}
            aria-current={isProfileActive() ? 'page' : undefined}
            aria-label={`${accountName()} — Profile & account settings`}
            title={compact() ? undefined : `${accountName()} — Profile & account settings`}
            onClick={() => { if (inDrawer) setDrawerOpen(false); }}
            onMouseEnter={(event) => { if (!inDrawer) showRailTip(`${accountName()} · Profile & settings`, event); }}
            onMouseLeave={hideRailTip}
            onFocus={(event) => { if (!inDrawer) showRailTip(`${accountName()} · Profile & settings`, event); }}
            onBlur={hideRailTip}
          >
            <Avatar
              src={profile()?.photoUrl}
              seed={profile()?.uid || user()?.uid}
              name={accountName()}
              size={36}
              silver={accountSilver()}
              variant="chip"
            />
            <span class="seller-rail-brand-txt">
              <strong>{accountName()}</strong>
              <small>{accountHandle()}</small>
            </span>
          </a>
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

        <div class="seller-rail-scroll" onScroll={hideRailTip}>
          <div class="seller-rail-group">
            <span class="seller-rail-cap">Workspace</span>
            <For each={workspaceItems()}>
              {(item) => (
                <a
                  href={hrefFor(item.to)}
                  class={['seller-rail-item', item.accent ? `is-${item.accent}` : '', { on: isItemActive(item) }]}
                  aria-current={isItemActive(item) ? 'page' : undefined}
                  aria-label={item.label}
                  onClick={() => { if (inDrawer) setDrawerOpen(false); }}
                  onMouseEnter={(event) => { if (!inDrawer) showRailTip(item.label, event); }}
                  onMouseLeave={hideRailTip}
                  onFocus={(event) => { if (!inDrawer) showRailTip(item.label, event); }}
                  onBlur={hideRailTip}
                >
                  <span class="seller-rail-icon"><RailSvg>{item.svg()}</RailSvg></span>
                  <span class="seller-rail-label">{item.label}</span>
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
                  aria-label={item.label}
                  onClick={() => { if (inDrawer) setDrawerOpen(false); }}
                  onMouseEnter={(event) => { if (!inDrawer) showRailTip(item.label, event); }}
                  onMouseLeave={hideRailTip}
                  onFocus={(event) => { if (!inDrawer) showRailTip(item.label, event); }}
                  onBlur={hideRailTip}
                >
                  <span class="seller-rail-icon"><RailSvg>{item.svg()}</RailSvg></span>
                  <span class="seller-rail-label">{item.label}</span>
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
              title="Power Tools seller suite"
            >
              <span>Power Tools</span>
              <span class="seller-rail-count">{POWERTOOLS_ITEMS.length}</span>
              <svg class="seller-rail-acc-chev" viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <path d="m6 9 6 6 6-6" />
              </svg>
            </button>
            <div class="seller-rail-acc-body">
              <div class="seller-rail-acc-inner">
                <For each={POWERTOOLS_ITEMS}>
                  {(item) => (
                    <a
                      href={hrefFor(item.to)}
                      class={[
                        'seller-rail-item',
                        item.accent ? `is-${item.accent}` : '',
                        { on: isItemActive(item) },
                      ]}
                      aria-current={isItemActive(item) ? 'page' : undefined}
                      aria-label={item.label}
                      onClick={() => { if (inDrawer) setDrawerOpen(false); }}
                      onMouseEnter={(event) => { if (!inDrawer) showRailTip(item.label, event); }}
                      onMouseLeave={hideRailTip}
                      onFocus={(event) => { if (!inDrawer) showRailTip(item.label, event); }}
                      onBlur={hideRailTip}
                    >
                      <span class="seller-rail-icon"><RailSvg>{item.svg()}</RailSvg></span>
                      <span class="seller-rail-label">{item.label}</span>
                    </a>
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
      <span class="seller-drawer-pill">+{POWERTOOLS_ITEMS.length}</span>
    </button>
  );

  const renderPortals = () => (
    <>
      <Show when={collapsed() && railTip()}>
        {(tip) => (
          <Portal mount={document.body}>
            <div
              class="seller-rail-portal-tip"
              role="tooltip"
              style={{ top: `${tip().top}px`, left: `${tip().left}px` }}
            >
              {tip().label}
            </div>
          </Portal>
        )}
      </Show>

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
