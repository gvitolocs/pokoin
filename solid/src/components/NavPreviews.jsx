import { createEffect, createSignal, For, Show, untrack } from 'solid-js';
import { fetchPortfolioHistory } from '@market/api.js';
import { listConversations } from '@market/chat-client.js';
import { openThread } from '@market/chat-dock-store.js';
import { POKO_DISPLAY, POKO_FULL_NAME, POKO_PEER, pokoPreview, readPokoHistory } from '@market/poko-chat.js';
import mascotUrl from '@market/assets/pokoin-mascot@8x.png';
import { chatPersonName, chatPersonPhoto, chatTime } from '@market/chat-format.js';
import { paintableChatPreviews, readChatPreviews, writeChatPreviews } from '@market/chat-history.js';
import { GAMES, game, gamePreviewHref, setPreferredGame } from '@market/game.js';
import {
  loadPortfolioHistory,
  peekPortfolioHistory,
  subscribePortfolioHistory,
} from '@market/portfolio-history-cache.js';
import { sparklineGeometry, sparklineIndexAt } from '@market/portfolio-sparkline.js';
import {
  formatDayLabel,
  formatHistoryDelta,
  historyWindowChange,
  previewHistoryMonth,
} from '@market/portfolio-history.js';
import { APP, DASHBOARD_HOME, DASHBOARD_SCAN } from '@market/punchouts.js';
import { OnlineAvatar } from './ChatPresence.jsx';
import { formatAssetsValue } from '@market/seller-currency.js';
import BuySellIcon from './buysell/BuySellIcon.jsx';
import { GameIcon } from './SearchToggles.jsx';
import { chatDock } from '../lib/chat-dock-loader.js';
import { accountProfile } from '../stores/account.js';
import { authUser, getBearer, signedIn } from '../stores/auth.js';
import { sellerCurrency } from '../stores/buyer.js';

/** Add thousands separators to a formatted fiat string like "660253.88 DKK" -> "660,253.88 DKK". */
function formatPreviewMoney(pkn, currency, { whole = false } = {}) {
  const raw = formatAssetsValue(pkn, currency);
  return raw.replace(/\d+(?:\.\d+)?/, (num) => {
    const val = Number(num);
    if (!Number.isFinite(val)) return num;
    return val.toLocaleString('en-US', whole && val >= 100
      ? { maximumFractionDigits: 0 }
      : { minimumFractionDigits: num.includes('.') ? 2 : 0, maximumFractionDigits: 2 });
  });
}

function formatPreviewDelta(change, currency) {
  const raw = formatHistoryDelta(change, currency);
  return raw.replace(/\d+(?:\.\d+)?/, (num) => {
    const val = Number(num);
    if (!Number.isFinite(val)) return num;
    return val.toLocaleString('en-US', {
      minimumFractionDigits: num.includes('.') ? 2 : 0,
      maximumFractionDigits: 2,
    });
  });
}

/**
 * Header hover cards. One lazy
 * chunk: Chrome imports it on the first hover / focus of a nav icon and
 * renders a preview only while its icon is hovered.
 */
export function MarketPreview() {
  const currentId = () => game().id;
  const [query, setQuery] = createSignal('');
  const filteredGames = () => {
    const q = query().trim().toLowerCase();
    const all = Object.values(GAMES);
    if (!q) return all;
    return all.filter((row) => row.name.toLowerCase().includes(q) || row.id.includes(q) || row.slug.includes(q));
  };
  return (
    <div class="nav-preview nav-preview-market" role="region" aria-label="Card games">
      <div class="game-picker-filter">
        <input
          type="search"
          class="game-picker-search"
          placeholder={`Filter ${Object.keys(GAMES).length} TCGs…`}
          aria-label="Filter trading card games"
          value={query()}
          onInput={(e) => setQuery(e.currentTarget.value)}
        />
      </div>
      <ul class="nav-preview-games">
        <For each={filteredGames()}>
          {(row) => (
            <li>
              <a
                class={{ 'nav-game': true, 'is-active': row.id === currentId() }}
                href={gamePreviewHref(row.id)}
                data-public-path="1"
                onClick={() => setPreferredGame(row.id)}
                aria-current={row.id === currentId() ? 'page' : undefined}
              >
                <GameIcon game={row} />
                <span class="nav-game-name">{row.name}</span>
              </a>
            </li>
          )}
        </For>
      </ul>
    </div>
  );
}

export function MessagesPreview() {
  const initial = untrack(() => (signedIn() ? paintableChatPreviews(readChatPreviews()).slice(0, 6) : []));
  const [rows, setRows] = createSignal(initial);
  const [ready, setReady] = createSignal(initial.length > 0);

  const uid = () => String(authUser()?.uid || accountProfile()?.uid || '');
  const pokoSubtitle = () => {
    const owner = uid();
    if (!owner) return 'Ask about cards, prices, and liquidity';
    return pokoPreview(readPokoHistory(owner).events);
  };
  const totalUnread = () => rows().reduce((sum, row) => sum + (Number(row?.unread) > 0 ? Number(row.unread) : 0), 0);

  createEffect(signedIn, (on) => {
    if (!on) {
      setRows([]);
      setReady(false);
      return undefined;
    }
    let live = true;
    const cached = paintableChatPreviews(readChatPreviews()).slice(0, 6);
    if (cached.length && !untrack(rows).length) {
      setRows(cached);
      setReady(true);
    }
    getBearer().then((token) => listConversations(token)).then((result) => {
      if (!live) return;
      const list = result?.conversations || [];
      writeChatPreviews(list);
      setRows(list.slice(0, 6));
      setReady(true);
    }).catch(() => {
      if (live) setReady(true);
    });
    return () => {
      live = false;
    };
  });

  return (
    <div class="nav-preview nav-preview-messages" role="region" aria-label="Recent messages">
      <div class="nav-msg-head">
        <span class="nav-msg-head-left">
          <span class="nav-msg-title">Messages</span>
          <Show when={totalUnread() > 0}>
            <span class="nav-msg-count" aria-label={`${totalUnread()} unread`}>
              {totalUnread() > 99 ? '99+' : totalUnread()}
            </span>
          </Show>
        </span>
        <Show when={signedIn()}>
          <a class="nav-msg-all" href={APP.messages}>
            Inbox
            <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true">
              <path fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" d="M6 3.5 10.5 8 6 12.5" />
            </svg>
          </a>
        </Show>
      </div>

      <Show when={signedIn()}>
        <button
          type="button"
          class="nav-msg-poko"
          onClick={() => {
            openThread(POKO_PEER, POKO_DISPLAY);
            chatDock.warm();
          }}
        >
          <span class="nav-msg-poko-orb" aria-hidden="true">
            <img src={mascotUrl} alt="" />
            <span class="nav-msg-poko-dot" />
          </span>
          <span class="nav-msg-poko-copy">
            <span class="nav-msg-poko-top">
              <span class="nav-msg-poko-name">{POKO_DISPLAY}</span>
              <span class="nav-msg-ai-pill">AI</span>
            </span>
            <span class="nav-msg-poko-sub">{pokoSubtitle()}</span>
          </span>
          <svg class="nav-msg-chevron" viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
            <path fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" d="M6 3.5 10.5 8 6 12.5" />
          </svg>
        </button>
      </Show>

      <Show when={!signedIn()}>
        <div class="nav-msg-empty">Sign in to message traders and chat with {POKO_FULL_NAME}.</div>
      </Show>

      <Show when={signedIn() && !ready() && !rows().length}>
        <div class="nav-msg-skeleton" aria-hidden="true">
          <div class="nav-msg-skel-row"><span class="nav-msg-skel-av" /><span class="nav-msg-skel-lines"><i /><i /></span></div>
          <div class="nav-msg-skel-row"><span class="nav-msg-skel-av" /><span class="nav-msg-skel-lines"><i /><i /></span></div>
        </div>
      </Show>

      <Show when={signedIn() && ready() && !rows().length}>
        <div class="nav-msg-empty">No conversations yet — message any seller from a card page.</div>
      </Show>

      <Show when={rows().length}>
        <div class="nav-msg-section">Recent</div>
        <ul class="nav-msg-list">
          <For each={rows()}>
            {(row) => {
              const unread = () => Number(row?.unread || 0);
              const when = () => chatTime(row?.updatedAt);
              return (
                <li>
                  <button
                    type="button"
                    class={['nav-msg-row', { 'is-unread': unread() > 0 }]}
                    onClick={() => {
                      openThread(row.peerUid, row.peerUsername, undefined, {
                        displayName: row.peerDisplayName,
                        photoUrl: row.peerPhotoUrl,
                      });
                      chatDock.warm();
                    }}
                  >
                    <OnlineAvatar
                      photoUrl={chatPersonPhoto(row)}
                      seed={row.peerUid}
                      name={chatPersonName(row)}
                      size={36}
                      presence={row.presence}
                    />
                    <span class="nav-msg-copy">
                      <span class="nav-msg-name">{chatPersonName(row)}</span>
                      <span class="nav-msg-preview">{row.preview || 'No messages yet'}</span>
                    </span>
                    <span class="nav-msg-meta">
                      <Show when={when()}><time class="nav-msg-time">{when()}</time></Show>
                      <Show when={unread() > 0}>
                        <span class="nav-msg-unread" aria-label={`${unread()} unread`}>
                          {unread() > 9 ? '9+' : unread()}
                        </span>
                      </Show>
                    </span>
                  </button>
                </li>
              );
            }}
          </For>
        </ul>
      </Show>
    </div>
  );
}

export function DashboardPreview() {
  const uid = () => String(authUser()?.uid || accountProfile()?.uid || '');
  const [days, setDays] = createSignal(untrack(() => peekPortfolioHistory(uid()) || []));
  const [pending, setPending] = createSignal(untrack(() => Boolean(signedIn() && !peekPortfolioHistory(uid()))));

  createEffect(
    () => (signedIn() ? uid() : ''),
    (owner) => {
      if (!owner) return undefined;
      let live = true;
      const cached = peekPortfolioHistory(owner);
      if (cached) setDays(cached);
      setPending(!cached);
      const show = (series) => { if (live) setDays(series); };
      const unsubscribe = subscribePortfolioHistory(owner, show);
      loadPortfolioHistory(owner, () => getBearer().then((token) => fetchPortfolioHistory(token)))
        .then(show)
        .catch(() => { /* a failed refresh keeps the painted series */ })
        .finally(() => {
          if (live) setPending(false);
        });
      return () => {
        live = false;
        unsubscribe();
      };
    },
  );

  const [hoverIdx, setHoverIdx] = createSignal(-1);
  const recent = () => previewHistoryMonth(days());
  const geo = () => sparklineGeometry(recent());
  const activePoint = () => {
    const g = geo();
    const idx = hoverIdx();
    if (!g || idx < 0 || idx >= g.coords.length) return null;
    return g.coords[idx];
  };
  const change = () => {
    const list = recent();
    if (list.length < 2) return null;
    const pt = activePoint();
    if (pt) {
      const start = Number(list[0].totalPkn) || 0;
      const delta = Math.round((pt.value - start) * 100) / 100;
      const pct = start > 0 ? (delta / start) * 100 : null;
      return { delta, pct, phrase: `since ${formatDayLabel(list[0].date)}` };
    }
    return historyWindowChange(list, '1M');
  };
  const deltaTone = () => {
    const c = change();
    if (!c || c.delta === 0) return 'flat';
    return c.delta > 0 ? 'up' : 'down';
  };
  const last = () => (days().length ? days()[days().length - 1].totalPkn : 0);
  const shownValue = () => (activePoint() ? activePoint().value : last());
  const onScrub = (event) => {
    const g = geo();
    if (!g) return;
    const rect = event.currentTarget.getBoundingClientRect();
    if (!(rect.width > 0)) return;
    const ratio = (event.clientX - rect.left) / rect.width;
    setHoverIdx(sparklineIndexAt(g.coords.length, ratio));
  };

  return (
    <div class="nav-preview nav-preview-dash" role="region" aria-label="Dashboard">
      <a
        class="nav-preview-assets"
        href={DASHBOARD_HOME}
        aria-label="Open Assets dashboard"
        onMouseLeave={() => setHoverIdx(-1)}
      >
        <span class="nav-preview-assets-head">
          <strong>Assets</strong>
          <span class="nav-preview-assets-cue">
            {activePoint()?.date ? formatDayLabel(activePoint().date) : '30d · Open ↗'}
          </span>
        </span>
        <Show when={pending()}><p>Loading your collection…</p></Show>
        <Show when={!pending() && !geo()}>
          <p>{signedIn() ? 'Scan cards to start the graph.' : 'Sign in to see your collection.'}</p>
        </Show>
        <Show when={days().length}>
          <span class="nav-preview-metrics">
            <span class="nav-preview-total">{formatPreviewMoney(shownValue(), sellerCurrency())}</span>
            <Show when={change()}>
              <span class={`nav-preview-delta is-${deltaTone()}`}>
                {formatPreviewDelta(change(), sellerCurrency())}
              </span>
            </Show>
          </span>
        </Show>
        <Show when={geo()}>
          {(g) => {
            const dot = () => activePoint() || g().last;
            return (
              <>
                <svg
                  class="nav-preview-chart"
                  viewBox={`0 0 ${g().width} ${g().height}`}
                  width={g().width}
                  height={g().height}
                  aria-hidden="true"
                  onMouseMove={onScrub}
                  onMouseLeave={() => setHoverIdx(-1)}
                >
                  <defs>
                    <linearGradient id="nav-assets-fill" x1="0" y1="0" x2="0" y2="1">
                      <stop offset="0%" stop-color="#ffd33d" stop-opacity="0.28" />
                      <stop offset="100%" stop-color="#ffd33d" stop-opacity="0.01" />
                    </linearGradient>
                  </defs>
                  <line x1="0" y1={g().topY} x2={g().width} y2={g().topY} class="nav-chart-grid" />
                  <line x1="0" y1={g().midY} x2={g().width} y2={g().midY} class="nav-chart-grid" />
                  <line x1="0" y1={g().baseY} x2={g().width} y2={g().baseY} class="nav-chart-grid" />
                  <path d={g().areaPath} fill="url(#nav-assets-fill)" />
                  <path d={g().linePath} fill="none" stroke="#ffd33d" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" />
                  <Show when={activePoint()}>
                    {(pt) => (
                      <line x1={pt().x} y1={g().topY} x2={pt().x} y2={g().baseY} class="nav-chart-cross" />
                    )}
                  </Show>
                  <circle cx={dot().x} cy={dot().y} r="6" fill="#ffd33d" fill-opacity="0.22" />
                  <circle cx={dot().x} cy={dot().y} r="3.2" fill="#ffd33d" stroke="#15121d" stroke-width="1.4" />
                </svg>
                <span class="nav-preview-axis">
                  <span>{formatDayLabel(g().first.date)}</span>
                  <span>{formatDayLabel(g().last.date)}</span>
                </span>
                <span class="nav-preview-bounds">
                  <span>Low {formatPreviewMoney(g().min, sellerCurrency(), { whole: true })}</span>
                  <span>High {formatPreviewMoney(g().max, sellerCurrency(), { whole: true })}</span>
                </span>
              </>
            );
          }}
        </Show>
      </a>
      <div class="nav-preview-actions">
        <a class="nav-scan tile-cta" href={DASHBOARD_SCAN} aria-label="Scan cards">
          <svg viewBox="0 0 72 100" width="72" height="100" aria-hidden="true">
            <rect x="1" y="1" width="70" height="98" rx="7" fill="#17131f" stroke="#6f5414" stroke-width="2" />
            <rect x="7" y="7" width="58" height="86" rx="4" fill="none" stroke="#ffd33d" stroke-width="2" />
            <path d="M11 20V11h9M52 11h9v9M11 80v9h9M52 89h9v-9" fill="none" stroke="#ffd33d" stroke-width="1.5" stroke-linecap="round" />
            <circle cx="36" cy="50" r="20" fill="#211b2b" stroke="#ffd33d" stroke-width="2" />
            <path d="M17 50h38" fill="none" stroke="#ffd33d" stroke-width="3" />
            <circle cx="36" cy="50" r="7" fill="#17131f" stroke="#ffd33d" stroke-width="3" />
            <circle cx="36" cy="50" r="2.5" fill="#ffd33d" />
          </svg>
          <strong>Scan cards</strong>
        </a>
        <a class="nav-cardgts tile-cta" href="/cardgts">
          <BuySellIcon size={32} />
          <strong>CardGTS</strong>
        </a>
      </div>
    </div>
  );
}
