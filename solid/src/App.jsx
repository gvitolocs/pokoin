import { createEffect, createSignal, Errored, getOwner, Loading, onCleanup, onSettled, runWithOwner, Show, untrack } from 'solid-js';
import { useLocation } from '@solidjs/router';
import { useGameNavigate } from './lib/game-navigate.js';
import { isSignInStagePath } from '@market/auth-path.js';
import { hasFullCookieConsent } from '@market/cookie-consent.js';
import { framedByChromeExtension } from '@market/extension-auth-bridge.js';
import { gameBasename, gameHref, gameIdFromPath, gameSwitchReloads, setGamePathSource, setGamePrefSource, setPreferredGame, subscribePreferredGame } from '@market/game.js';
import { isGamePrivatePath } from '@market/game-private-path.js';
import { legacyDashboardHref } from '@market/punchouts.js';
import { warmRecentsRail } from '@market/recents-rail.js';
import { isDashboardHost } from '@market/scan-api.js';
import { subscribeOriginDown } from '@market/working-page.js';
import { trackJourney, trackPageView } from '@market/ux-journey.js';
import { getChatDock, openChatList, subscribeChatDock } from '@market/chat-dock-store.js';
import '@market/chat-dock.css';
import Chrome from './components/Chrome.jsx';
import CookieBanner from './components/CookieBanner.jsx';
import WorkingOnIt from './components/WorkingOnIt.jsx';
import ScanDeskSkeleton, { isScanDeskPath } from './components/ScanDeskSkeleton.jsx';
import SellerDeskSkeleton, { isSellerDeskPath } from './components/SellerDeskSkeleton.jsx';
import mascotUrl from '@market/assets/pokoin-mascot@8x.png';
import { isBarePath } from './lib/bare-pages.js';
import { chatDock } from './lib/chat-dock-loader.js';
import { whenIdle } from './lib/idle.js';
import { afterHero, isDeskPath, releaseHero } from '@market/hero-gate.js';
import { warmLikelyRoutes } from './lib/route-warmup.js';
import { setLinkNavigator, setPublicLinkNavigator } from './lib/yield-nav.js';
import { reportClientError } from './lib/client-error.js';
import { refreshAccount, watchAccount } from './stores/account.js';
import { signedIn, warmAuthWhenIdle, watchDeskSession } from './stores/auth.js';
import { ensureSellerSettings } from './stores/buyer.js';
import { startCartSync } from './stores/cart.js';

/** Route placeholder: keeps the desk shell, no CLS. */
// A full viewport: with 55vh the footer showed under a cold route chunk and
// jumped away when the page painted (CLS 0.1–0.2 on every deep link).
function RoutePending(props) {
  return (
    <Show
      when={isScanDeskPath(props.pathname)}
      fallback={(
        <Show
          when={isSellerDeskPath(props.pathname)}
          fallback={<div class="page desk" style={{ 'min-height': '100vh' }} role="status" aria-busy="true" />}
        >
          <SellerDeskSkeleton pathname={props.pathname} />
        </Show>
      )}
    >
      <ScanDeskSkeleton />
    </Show>
  );
}

// The placeholder can repaint on the same failure; a route error is one step.
let routeErrorTracked = null;

function RouteError(props) {
  // A route chunk from an older release that this version no longer has:
  // public/chunk-reload.js reloads once the file or a newer shell is live.
  const updating = Boolean(window.__pokoinChunkReload?.(props.error));
  if (!updating) reportClientError(props.error, signedIn());
  // The step says a route failed to render and names the error class: the
  // message itself is a stack of internals and belongs in the journal, not here.
  if (routeErrorTracked !== props.error) {
    routeErrorTracked = props.error;
    trackJourney('error_shown', {
      type: 'route_error',
      code: String(props.error?.code || props.error?.name || 'route_error'),
    });
  }
  const detail = String(props.error?.message || props.error || '').slice(0, 200);
  if (updating) {
    return (
      <div class="page desk" style={{ padding: '2.5rem 1.25rem', color: 'var(--muted)' }} role="status">
        Loading the latest Pokoin…
      </div>
    );
  }
  return (
    <div class="page desk nf-page" role="alert">
      <section class="nf-stage" aria-labelledby="route-err-heading">
        <div class="nf-card-col">
          <div class="nf-card" aria-hidden="true">
            <div class="nf-card-holo" />
            <div class="nf-card-inner">
              <div class="nf-card-head">
                <span class="nf-card-rarity">MISPRINT</span>
                <span class="nf-card-hp"><em>HP</em> ERR</span>
              </div>
              <div class="nf-card-art">
                <div class="nf-card-grid" />
                <div class="nf-card-glow" />
                <span class="nf-sparkle nf-sp-1" />
                <span class="nf-sparkle nf-sp-2" />
                <span class="nf-sparkle nf-sp-3" />
                <img
                  class="nf-card-mascot"
                  src={mascotUrl}
                  alt=""
                  width="112"
                  height="112"
                  decoding="async"
                />
                <span class="nf-card-badge">!</span>
              </div>
              <div class="nf-card-body">
                <div class="nf-card-move">
                  <span class="nf-energy" />
                  <strong>Binder Jam</strong>
                  <span class="nf-dmg">ERR</span>
                </div>
                <p class="nf-card-flavor">
                  Poko tripped over a fresh sleeve while loading this page. Hit Try again to reshuffle.
                </p>
              </div>
              <div class="nf-card-foot">
                <span class="nf-card-set">PKN ERR ★</span>
                <span class="nf-card-path">pokoin.com</span>
              </div>
            </div>
          </div>
        </div>

        <div class="nf-copy-col">
          <p class="nf-kicker">POKOIN · PAGE ERROR</p>
          <h1 id="route-err-heading" class="nf-title">Something went wrong loading this page.</h1>
          <Show when={detail}>
            <p class="nf-lede">
              <code class="nf-path-chip">{detail}</code>
            </p>
          </Show>
          <div class="nf-actions">
            <button type="button" class="btn" onClick={() => props.reset()}>Try again</button>
            <button
              type="button"
              class="btn ghost"
              onClick={() => typeof window !== 'undefined' && window.location.reload()}
            >
              Reload page
            </button>
            <a class="btn ghost" href={gameHref('/marketplace')}>Browse marketplace</a>
          </div>
        </div>
      </section>
    </div>
  );
}

/** Leave this host or game prefix for the same page elsewhere. */
function DashboardMarketHandoff(props) {
  onSettled(() => {
    window.location.replace(props.target);
  });
  return (
    <div class="page desk" style={{ padding: '2.5rem 1.25rem', color: 'var(--muted)' }} role="status">
      Opening Pokoin…
    </div>
  );
}

/**
 * Root layout: the header stays mounted across
 * navigations; only the route content swaps. Loading covers a route chunk /
 * first data read; once a page has rendered, revalidation keeps it visible.
 * Shell extras: the cookie notice, invite-code claims, the origin-down page,
 * and the chat dock — its own chunk, loaded when the page goes idle.
 */
export default function App(props) {
  // Claimed clicks navigate to the full URL path: an unprefixed link the hrefs missed
  // still stays on this game (gameHref) instead of leaving the router base.
  const navigate = useGameNavigate();
  setLinkNavigator((path, options) => navigate(gameHref(path), options));
  setPublicLinkNavigator((path, options) => navigate(path, { ...options, gamePath: true }));
  const location = useLocation();
  // Before Chrome renders: game() follows the router, so a TCG switch does not
  // reload the document. Unset on teardown so a later tree is not stuck on a
  // disposed location.
  const [gamePrefTick, setGamePrefTick] = createSignal(0);
  const stopPrefSub = subscribePreferredGame(() => setGamePrefTick((n) => n + 1));
  setGamePathSource(() => location.pathname);
  setGamePrefSource(() => gamePrefTick());
  // Sync searchbar TCG preference whenever the URL explicitly names a game (`/pokemon/marketplace`, `/one-piece/...`).
  const initialExplicitGame = gameIdFromPath(untrack(() => location.pathname));
  if (initialExplicitGame) setPreferredGame(initialExplicitGame);
  onCleanup(() => {
    stopPrefSub();
    setGamePathSource(null);
    setGamePrefSource(null);
  });
  const framed = framedByChromeExtension();
  const [originDown, setOriginDown] = createSignal(typeof window !== 'undefined' && Boolean(window.__pokoinOriginDown));
  const [messagesUnread, setMessagesUnread] = createSignal(0);

  const owner = getOwner();
  // Firebase Auth after the first paint; buyer currency once a session exists.
  // Idle: the chat dock, invite-code claims, the account cart sync, the
  // Recently seen rail (market/src/recents-rail.js: ready before the
  // marketplace opens) and the Google reviews badge — none of them is on the
  // first paint.
  onSettled(() => {
    // React legacy tripwire (lib/react-legacy.js): the entry names whatever
    // would once have picked the React UI; report it so the console, test
    // crawls and the API journal show where React is still referenced.
    const legacy = window.__POKOIN_REACT_LEGACY__;
    if (legacy) reportClientError(new Error(`[react-legacy] ${legacy} ${location.pathname}`));
    // On a card desk these wait for its hero scan (market/src/hero-gate.js).
    const stopAuthWait = afterHero(warmAuthWhenIdle);
    const stopDeskSession = watchDeskSession(() => refreshAccount());
    const unsubscribe = subscribeOriginDown(() => setOriginDown(true));
    const openDock = () => { if (getChatDock().open) chatDock.warm(); };
    const unsubscribeDock = subscribeChatDock(openDock);
    openDock();
    document.documentElement.classList.toggle('is-extension-desk', framed);
    let cancelIdle = () => {};
    let stopWarm = () => {};
    const stopIdleWait = afterHero(() => { cancelIdle = whenIdle(() => {
      if (!location.pathname.startsWith('/mypokoin')) warmLikelyRoutes();
      startCartSync();
      if (!isSignInStagePath(location.pathname)) {
        import('./lib/auth-warm.js').then(({ warmSignIn }) => { stopWarm = warmSignIn(() => !signedIn()); }).catch(() => {});
      }
      void warmRecentsRail({ account: signedIn() });
      import('./lib/referral-claim.js')
        .then(({ watchReferralClaims }) => runWithOwner(owner, () => watchReferralClaims(location)))
        .catch(() => {});
      // Google's store badge is a third-party widget: only after "Accept all".
      if (hasFullCookieConsent()) {
        import('@market/google-reviews.js').then(({ showReviewsBadge }) => showReviewsBadge()).catch(() => {});
      }
    }); });
    return () => {
      stopAuthWait();
      stopIdleWait();
      stopDeskSession();
      unsubscribe();
      unsubscribeDock();
      cancelIdle();
      stopWarm();
      document.documentElement.classList.remove('is-extension-desk');
    };
  });
  createEffect(() => signedIn(), (on) => {
    if (on) ensureSellerSettings();
  });
  watchAccount();

  // Test boards and the extension sign-in bridge are bare pages: no header, no origin-down page, and they stay on the legacy
  // dashboard host.
  const bare = () => isBarePath(location.pathname);
  // The sign-in pages fill the window too, but they belong to pokoin.com alone.
  const alone = () => bare() || isSignInStagePath(location.pathname);
  // Account and site pages live on the Pokemon apex: /one-piece/wallet reloads
  // as /wallet. The router keeps the game prefix in pathname.
  const gameBase = () => gameBasename(location.pathname);
  const routerPath = () => location.pathname.slice(gameBase().length) || '/';
  const gamePrivate = () => Boolean(gameBase()) && isGamePrivatePath(routerPath());
  // Back/forward (or anything else) that lands on another game off the
  // marketplace home keeps today's full document load. Crossing into the
  // marketplace home stays in this shell.
  let seenPath = untrack(() => location.pathname);
  if (!isDeskPath(seenPath)) releaseHero();
  trackPageView(seenPath);
  createEffect(() => location.pathname, (pathname) => {
    if (!isDeskPath(pathname)) releaseHero();
    if (pathname === seenPath) return;
    const prev = seenPath;
    seenPath = pathname;
    const explicitGame = gameIdFromPath(pathname);
    if (explicitGame) setPreferredGame(explicitGame);
    trackPageView(pathname);
    if (gameSwitchReloads(prev, pathname)) window.location.reload();
  }, { defer: true });
  const route = () => (
    <Errored fallback={(err, reset) => <RouteError error={err()} reset={reset} />}>
      <Loading fallback={<RoutePending pathname={location.pathname} />}>{props.children}</Loading>
    </Errored>
  );

  if (isDashboardHost() && !untrack(bare)) {
    return <DashboardMarketHandoff target={untrack(() => legacyDashboardHref(location.pathname, location.search))} />;
  }

  return (
    <Show when={!gamePrivate()} fallback={<DashboardMarketHandoff target={`${routerPath()}${location.search || ''}`} />}>
    <Show when={!alone()} fallback={route()}>
      <Show when={!(originDown() && !framed)} fallback={<WorkingOnIt />}>
        <Chrome onMessagesUnread={setMessagesUnread}>{route()}</Chrome>
        <CookieBanner />
        <Show when={chatDock.mod()} fallback={(() => {
          let hoverTimer = null;
          const clearHover = () => {
            if (hoverTimer) { clearTimeout(hoverTimer); hoverTimer = null; }
          };
          return (
            <button
              type="button"
              class="chat-fab"
              aria-label={messagesUnread() ? `Open messages, ${messagesUnread()} unread` : 'Open messages'}
              onPointerEnter={(event) => {
                if (event.pointerType !== 'mouse') return;
                chatDock.warm();
                clearHover();
                hoverTimer = setTimeout(() => {
                  hoverTimer = null;
                  openChatList(undefined, { hover: true });
                }, 90);
              }}
              onPointerLeave={clearHover}
              onClick={() => {
                clearHover();
                openChatList();
                chatDock.warm();
              }}
            >
              <svg class="chat-fab-ico" viewBox="0 0 24 24" width="24" height="24" aria-hidden="true">
                <path fill="currentColor" d="M12 3C6.75 3 2.5 6.8 2.5 11.5c0 2.48 1.18 4.72 3.08 6.27-.14 1.12-.58 2.26-1.26 3.1a.45.45 0 0 0 .42.72c1.82-.2 3.44-.83 4.68-1.63.82.19 1.68.29 2.58.29 5.25 0 9.5-3.8 9.5-8.5S17.25 3 12 3Z" />
                <circle cx="8.5" cy="11.5" r="1.25" fill="#14121d" />
                <circle cx="12" cy="11.5" r="1.25" fill="#14121d" />
                <circle cx="15.5" cy="11.5" r="1.25" fill="#14121d" />
              </svg>
              <Show when={messagesUnread() > 0}><span class="chat-fab-badge" aria-hidden="true">{messagesUnread() > 9 ? '9+' : messagesUnread()}</span></Show>
            </button>
          );
        })()}>
          {(mod) => {
            const Dock = untrack(mod).default;
            return <Dock />;
          }}
        </Show>
      </Show>
    </Show>
    </Show>
  );
}
