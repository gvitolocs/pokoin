import { children, createEffect, createSignal, For, lazy, Loading, Match, Show, Switch, untrack } from 'solid-js';
import { useSearchParams } from '@solidjs/router';
import { fetchAllSellerListings, fetchCollectionSummary } from '@market/api.js';
import { accountHeading, accountLede } from '@market/auth-session.js';
import { liveInventoryListings, summarizeLiveInventory } from '@market/inventory-listings.js';
import { formatPknNumber } from '@market/pkn.js';
import { setPriceUnit } from '@market/price-unit.js';
import { portfolioTilesFromSummary, readPortfolioTilesCache, writePortfolioTilesCache } from '@market/portfolio-tiles-cache.js';
import { orderActivity, sellerSetupSteps, timeAgo } from '@market/profile-overview.js';
import { DASHBOARD_HOME } from '@market/punchouts.js';
import { endActiveScanSessionForSignOut } from '@market/scan-api.js';
import { formatSellerPrice, sellerListCurrency } from '@market/seller-currency.js';
import Avatar from '../components/Avatar.jsx';
import { DeskPanel, EmptyDesk, Metric, MetricGrid, PageHead } from '../components/Desk.jsx';
import CardTraderConnectPanel, { CT_TOKEN_DOCS } from '../components/profile/CardTraderConnectPanel.jsx';
import { ctLinkDirection, ctLinkOption } from '../components/profile/cardtrader-link.js';
import DisplayNameEditor from '../components/profile/DisplayNameEditor.jsx';
import { Icon } from '../components/profile/profile-icons.jsx';
import QuickTiles from '../components/profile/QuickTiles.jsx';
import SellerApiPanel from '../components/profile/SellerApiPanel.jsx';
import { PknPayoutToggle, ShipFromCountrySelect, ShowOnlineToggle, StripeConnectButton } from '../components/profile/SellerShippingSettings.jsx';
import TelegramConnectPanel from '../components/profile/TelegramConnectPanel.jsx';
import UsernameEditor from '../components/profile/UsernameEditor.jsx';
import WipeAllInventory from '../components/profile/WipeAllInventory.jsx';
import SignedIn from '../components/SignedIn.jsx';
import { allowMypokoinPreview, MYPOKOIN_PREVIEW_BANNER } from './mypokoin-preview.js';
import { accountAdmin, accountProfile, accountSilver, availablePkn } from '../stores/account.js';
import { authUid, authUser, getBearer } from '../stores/auth.js';
import { publishSellerSettings, sellerSettings as loadedSellerSettings, sellerSettingsFailed } from '../stores/buyer.js';
import { priceUnit } from '../stores/price-unit.js';

// The cropper loads only when someone edits their photo.
const AvatarEditor = lazy(() => import('../components/profile/AvatarEditor.jsx'));

function money({ currency, amount }) {
  return currency === 'EUR' ? `€${(amount / 100).toFixed(2)}` : `${formatPknNumber(amount)} PKN`;
}

/** 0x1234…abcd for an address. */
function shortAddress(address) {
  const value = String(address || '');
  if (value.length < 12) return value || '—';
  return `${value.slice(0, 6)}…${value.slice(-4)}`;
}

/** React WalletProvider's address + balance: the browser's connected wallet, if any. */
function createWallet() {
  const [address, setAddress] = createSignal('');
  const [balance, setBalance] = createSignal(0);
  let saved = '';
  try {
    saved = localStorage.getItem('pokoin.walletAddress') || '';
  } catch (_) {
    saved = '';
  }
  if (saved) {
    setAddress(saved);
    import('@market/wallet-chain.js')
      .then(({ fetchWalletBalance }) => fetchWalletBalance(saved.toLowerCase()))
      .then((next) => setBalance(next.balance))
      .catch(() => setBalance(0));
  }
  return { address, balance };
}

/**
 * Cards owned and live listings, painted from the dashboard tile cache first.
 * The collection summary carries the exact live totals. The listings API is
 * only the fallback when that summary has no `listed` or the request fails.
 */
function createPortfolioTiles(uid) {
  const [owned, setOwned] = createSignal(null);
  const [listed, setListed] = createSignal(null);

  createEffect(uid, (id) => {
    if (!id) return undefined;
    let cancelled = false;
    const cached = readPortfolioTilesCache(id);
    // A cache row written by a listings-only patch has ownedCards 0 by default,
    // so only trust owned counts from a row that also has a summary behind it.
    setOwned(cached?.uniqueItems || cached?.ownedCards ? cached.ownedCards : null);
    setListed(() => (cached?.listed && !cached.listed.failed ? cached.listed : null));
    getBearer()
      .then((token) => fetchCollectionSummary(token)
        .then((data) => ({ token, data }))
        .catch(() => ({ token, data: null })))
      .then(({ token, data }) => {
        if (cancelled) return undefined;
        if (data) {
          const next = portfolioTilesFromSummary(data);
          writePortfolioTilesCache(id, next);
          setOwned(next.ownedCards);
          if (next.listed) {
            setListed(() => next.listed);
            return undefined;
          }
        }
        return fetchAllSellerListings(id, token).then((payload) => {
          if (cancelled) return;
          const rows = payload.listings || payload.items || [];
          const summary = summarizeLiveInventory(liveInventoryListings(rows));
          writePortfolioTilesCache(id, { listed: summary });
          setListed(() => summary);
        });
      })
      .catch(() => {});
    return () => { cancelled = true; };
  });

  return { owned, listed };
}

/** Bought + sold orders, live — the same two queries as /orders. */
function createOrderRows(uid) {
  const [rows, setRows] = createSignal(null);

  createEffect(uid, (id) => {
    if (!id) return undefined;
    let bought = null;
    let sold = null;
    const emit = () => {
      if (bought && sold) setRows([...bought, ...sold]);
    };
    const toRows = (snap) => snap.docs.map((doc) => ({ id: doc.id, ...doc.data() }));
    let cancelled = false;
    let unsubBuy = null;
    let unsubSell = null;
    import('@market/firebase-client.js')
      .then(({ loadFirestore }) => loadFirestore())
      .then(({ firestore, collection, onSnapshot, query, where }) => {
        if (cancelled) return;
        unsubBuy = onSnapshot(
          query(collection(firestore, 'orders'), where('uid', '==', id)),
          (snap) => { bought = toRows(snap); emit(); },
          () => { bought = bought || []; emit(); },
        );
        unsubSell = onSnapshot(
          query(collection(firestore, 'orders'), where('sellerUids', 'array-contains', id)),
          (snap) => { sold = toRows(snap); emit(); },
          () => { sold = sold || []; emit(); },
        );
      }, () => {
        if (cancelled) return;
        bought = bought || [];
        sold = sold || [];
        emit();
      });
    return () => {
      cancelled = true;
      unsubBuy?.();
      unsubSell?.();
    };
  });

  return rows;
}

function SetupRow(props) {
  // Resolved once: the CardTrader panel inside must mount a single time.
  const body = children(() => props.body);
  const state = () => (props.step.loading ? 'loading' : props.step.done ? 'done' : props.step.started ? 'started' : 'todo');
  return (
    <li class={`setup-row is-${state()}`}>
      <div class="setup-row-main">
        <span class="setup-mark" aria-hidden="true">
          <Show when={props.step.done}><Icon name="check" size={14} /></Show>
        </span>
        <span class="setup-text">
          <strong>{props.title}</strong>
          <span class="setup-meta">{props.step.loading ? 'Checking…' : props.meta}</span>
        </span>
        <span class="setup-action">{props.action}</span>
      </div>
      <Show when={body()}>
        <div class="setup-row-body" hidden={!props.open}>{body()}</div>
      </Show>
    </li>
  );
}

function ProfileDesk() {
  const wallet = createWallet();
  const [editing, setEditing] = createSignal(false);
  const [toast, setToast] = createSignal('');
  const [shipFromCountry, setShipFromCountry] = createSignal(null);
  const [stripeStatus, setStripeStatus] = createSignal(null);
  const [cardTrader, setCardTrader] = createSignal(null);
  const [setupError, setSetupError] = createSignal('');
  const [ctOpen, setCtOpen] = createSignal(false);
  const [dangerMessage, setDangerMessage] = createSignal('');
  const [dangerError, setDangerError] = createSignal('');
  const [sellerSettingsPatch, setSellerSettingsPatch] = createSignal(null);
  const profile = accountProfile;
  // D000040: the side panel has no Firebase user; never read its fields bare.
  const user = () => authUser() || null;
  const uid = () => profile()?.uid || authUid() || '';
  const tiles = createPortfolioTiles(uid);
  const orderRows = createOrderRows(uid);

  createEffect(toast, (text) => {
    if (!text) return undefined;
    const timer = setTimeout(() => setToast(''), 3200);
    return () => clearTimeout(timer);
  });

  const name = () => accountHeading(user(), profile());
  const photoUrl = () => profile()?.photoUrl || '';
  const silverUntil = () => {
    const until = profile()?.silverUntil;
    return until ? (until.toISOString?.().slice(0, 10) || until) : '';
  };

  const sellerSettings = () => (loadedSellerSettings() || sellerSettingsPatch()
    ? { ...(loadedSellerSettings() || {}), ...(sellerSettingsPatch() || {}) }
    : null);
  function onSettingChoice(patch) {
    const merged = { ...(sellerSettings() || {}), ...patch };
    setSellerSettingsPatch((current) => ({ ...(current || {}), ...patch }));
    publishSellerSettings(merged);
  }
  const setup = () => sellerSetupSteps({ shipFromCountry: shipFromCountry(), stripe: stripeStatus(), cardTrader: cardTrader() });
  const step = () => Object.fromEntries(setup().steps.map((row) => [row.key, row]));
  const activity = () => (orderRows() ? orderActivity(orderRows(), uid()) : null);
  const listedCount = () => (tiles.listed() ? `${tiles.listed().listings}` : '—');
  const ctUser = () => cardTrader()?.metadata?.user?.username || cardTrader()?.metadata?.seller?.name || '';
  const ctOneDayReady = () => cardTrader()?.metadata?.oneDayReady === true || cardTrader()?.syncSummary?.mode === 'one_day_ready';
  const ctLink = () => (ctOneDayReady() ? '1-Day Ready' : `inventory linked ${ctLinkOption(ctLinkDirection(cardTrader())).label}`);
  // Unknown after a failed load = the default (PKN on); the switch still saves.
  const acceptsPkn = () => (sellerSettings() ? sellerSettings().acceptsPkn !== false : (sellerSettingsFailed() ? true : null));
  const localCurrency = () => sellerListCurrency({ acceptsPkn: false, shipFromCountry: shipFromCountry() });
  const pknMeta = () => (acceptsPkn() == null
    ? 'Checking…'
    : acceptsPkn()
      ? 'Buyers can pay you with site PKN or by card.'
      : `Card payments only — your prices show in ${localCurrency()}.${stripeStatus()?.ready ? '' : ' Connect Stripe to get paid.'}`);
  // Unknown after a failed load = the default (shared); the switch still saves.
  const showOnline = () => (sellerSettings() ? sellerSettings().showOnline !== false : (sellerSettingsFailed() ? true : null));
  const presenceMeta = () => (showOnline() == null
    ? 'Checking…'
    : showOnline()
      ? 'Traders you have a conversation with see when you are online and when you were last here.'
      : 'Hidden in messages — nobody sees your last time, and you see nobody else\'s.');
  const stripeMeta = () => (stripeStatus()?.ready
    ? 'Payouts ready for card sales.'
    : step().stripe.started
      ? 'Onboarding started — finish it on Stripe.'
      : shipFromCountry()
        ? 'Connect Stripe to get paid for card sales.'
        : 'Choose a ship-from country first.');

  async function signOutEverywhere() {
    await endActiveScanSessionForSignOut(getBearer);
    const { firebaseAuth, signOut } = await import('@market/firebase-signin.js');
    await signOut(firebaseAuth);
  }

  return (
    <div class="page desk profile-page">
      <section class="profile-hero">
        <PageHead
          kicker="Account"
          title={(
            <span class="profile-title-row">
              <DisplayNameEditor onSaved={setToast} />
              <Show when={accountSilver()}>
                <span class="profile-silver-chip" title={silverUntil() ? `Silver until ${silverUntil()}` : 'Silver'}>
                  Silver{silverUntil() ? ` · until ${silverUntil()}` : ''}
                </span>
              </Show>
              <Show when={accountAdmin()}><span class="profile-role-chip">Admin</span></Show>
            </span>
          )}
          meta={<UsernameEditor onSaved={setToast} />}
          lede={accountLede(user())}
          leading={(
            <button
              class="profile-avatar-button"
              type="button"
              onClick={() => setEditing(true)}
              aria-label={photoUrl() ? 'Change profile photo' : 'Add a profile photo'}
              title={photoUrl() ? 'Change profile photo' : 'Add a profile photo'}
            >
              <Avatar src={photoUrl()} seed={uid()} name={name()} size={88} silver={accountSilver()} />
              <span class="profile-avatar-badge" aria-hidden="true">
                <svg viewBox="0 0 24 24" width="16" height="16"><path fill="currentColor" d="M9 3 7.2 5H4a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V7a2 2 0 0 0-2-2h-3.2L15 3H9Zm3 5a4.5 4.5 0 1 1 0 9 4.5 4.5 0 0 1 0-9Zm0 2a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5Z" /></svg>
              </span>
            </button>
          )}
        >
          <div class="profile-mypokoin">
            <MyPokoinTile />
          </div>
        </PageHead>
        <MetricGrid>
          <Metric value={tiles.owned() ?? '—'} label="Cards owned" />
          <Metric value={listedCount()} label="Live listings" />
          <Metric value={formatPknNumber(availablePkn())} label="Site PKN" />
          <Metric
            value={wallet.balance() ? wallet.balance().toFixed(2) : '0'}
            label="Chain PKN"
            hint={wallet.address() ? shortAddress(wallet.address()) : 'No wallet linked'}
          />
        </MetricGrid>
      </section>
      <Show when={toast()}><p class="profile-toast" role="status">{toast()}</p></Show>
      <Show when={editing()}>
        <Loading fallback={null}>
          <AvatarEditor onClose={() => setEditing(false)} onSaved={setToast} name={name()} seed={uid()} photoUrl={photoUrl()} />
        </Loading>
      </Show>

      <QuickTiles
        toShip={activity()?.toShip || 0}
        username={profile()?.username || ''}
        admin={accountAdmin()}
        onNote={setToast}
      />

      <div class="profile-split">
        <DeskPanel
          title="Seller setup"
          class="profile-setup"
          extra={<span class="setup-count">{setup().done} / {setup().total} complete</span>}
        >
          <div
            class="setup-progress"
            role="progressbar"
            aria-label="Seller setup"
            aria-valuemin={0}
            aria-valuemax={setup().total}
            aria-valuenow={setup().done}
          >
            <span style={{ width: `${Math.round((100 * setup().done) / setup().total)}%` }} />
          </div>
          <ol class="setup-list">
            <SetupRow
              step={step().country}
              title="Ship-from country"
              meta={shipFromCountry() ? 'Used on your listings and for shipping rates.' : 'Required before your first physical listing.'}
              action={(
                <ShipFromCountrySelect
                  value={shipFromCountry() || ''}
                  onChange={(next) => {
                    setShipFromCountry(next);
                    // Opted-out sellers price in this country's currency.
                    if (sellerSettings() && next) publishSellerSettings({ ...sellerSettings(), shipFromCountry: next });
                  }}
                  onLoaded={setShipFromCountry}
                  onError={setSetupError}
                />
              )}
            />
            <SetupRow
              step={step().stripe}
              title="Stripe payouts"
              meta={(
                <>
                  {stripeMeta()}{' '}
                  <a class="setup-fees-link" href="https://stripe.com/connect/pricing" target="_blank" rel="noopener noreferrer">
                    Stripe Connect fees ↗
                  </a>
                </>
              )}
              action={(
                <StripeConnectButton
                  disabled={!shipFromCountry()}
                  shipFromCountry={shipFromCountry() || ''}
                  onCountrySaved={setShipFromCountry}
                  onError={setSetupError}
                  onStatus={(status) => setStripeStatus(() => status)}
                />
              )}
            />
            <SetupRow
              step={{ done: acceptsPkn() != null, loading: acceptsPkn() == null }}
              title="Get paid in PKN"
              meta={pknMeta()}
              action={<PknPayoutToggle acceptsPkn={acceptsPkn()} onChange={onSettingChoice} onError={setSetupError} />}
            />
            <SetupRow
              step={{ done: showOnline() != null, loading: showOnline() == null }}
              title="Show when I'm online"
              meta={presenceMeta()}
              action={<ShowOnlineToggle showOnline={showOnline()} onChange={onSettingChoice} onError={setSetupError} />}
            />
            <SetupRow
              step={step().cardtrader}
              title="CardTrader"
              meta={cardTrader()?.connected
                ? `Connected${ctUser() ? ` as ${ctUser()}` : ''} · ${ctLink()}.`
                : 'Optional — import your CardTrader stock and list there from Scan.'}
              open={ctOpen()}
              action={(
                <button
                  type="button"
                  class="btn btn-cardtrader"
                  aria-expanded={String(ctOpen())}
                  onClick={() => {
                    // Connect sends the seller to CardTrader for their API token
                    // and opens the paste field here for when they come back.
                    if (!ctOpen() && !cardTrader()?.connected) window.open(CT_TOKEN_DOCS, '_blank', 'noopener,noreferrer');
                    setCtOpen((open) => !open);
                  }}
                >
                  {ctOpen() ? 'Close' : cardTrader()?.connected ? 'Manage' : 'Connect'}
                </button>
              )}
              body={<CardTraderConnectPanel onStatus={(status) => setCardTrader(() => status)} showWipe={false} />}
            />
          </ol>
          <Show when={setupError()}><p class="setup-error" role="alert">{setupError()}</p></Show>
        </DeskPanel>

        <DeskPanel title="Poko on Telegram & Discord" class="profile-poko">
          <TelegramConnectPanel />
        </DeskPanel>

        <DeskPanel title="Card Rails & API tokens" class="profile-seller-api">
          <SellerApiPanel />
        </DeskPanel>
      </div>

      <div class="profile-split">
        <DeskPanel title="Recent activity" flush extra={activity()?.total ? <a href="/orders">View all</a> : null}>
          <Switch>
            <Match when={!activity()}><p class="activity-wait">Loading orders…</p></Match>
            <Match when={activity().recent.length}>
              <ul class="activity-list">
                <For each={activity().recent}>
                  {(row) => (
                    <li>
                      <a class="activity-row" href="/orders">
                        <span class={`activity-icon is-${row.role}`}><Icon name={row.role} size={16} /></span>
                        <span class="activity-main">
                          <strong>{row.role === 'sold' ? 'Sold' : 'Bought'} {row.title}</strong>
                          <span class={`activity-status tone-${row.status.tone}`}>{row.status.label} · {money(row.money)}</span>
                        </span>
                        <time class="activity-when" datetime={row.at ? new Date(row.at).toISOString() : undefined}>{timeAgo(row.at)}</time>
                      </a>
                    </li>
                  )}
                </For>
              </ul>
            </Match>
            <Match when={true}>
              <EmptyDesk nested title="No orders yet" lede="Cards you buy or sell on Pokoin show up here.">
                <a class="btn" href="/marketplace">Browse the marketplace</a>
              </EmptyDesk>
            </Match>
          </Switch>
        </DeskPanel>

        <DeskPanel title="Selling snapshot" class="profile-snapshot">
          <dl class="snapshot-list">
            <div>
              <dt>Live listings</dt>
              <dd>{listedCount()}</dd>
            </div>
            <div class={activity()?.toShip ? 'is-alert' : ''}>
              <dt>Orders to ship</dt>
              <dd>{activity() ? activity().toShip : '—'}</dd>
            </div>
            <div>
              <dt>Sales · 30 days</dt>
              <dd>
                {activity() ? activity().sales30d : '—'}
                <Show when={activity() && (activity().salesEurCents30d || activity().salesPkn30d)}>
                  <span class="snapshot-sub">
                    {[
                      activity().salesEurCents30d ? money({ currency: 'EUR', amount: activity().salesEurCents30d }) : '',
                      activity().salesPkn30d ? formatSellerPrice(activity().salesPkn30d, localCurrency()) : '',
                    ].filter(Boolean).join(' · ')}
                  </span>
                </Show>
              </dd>
            </div>
          </dl>
          <a class="btn ghost snapshot-cta" href={DASHBOARD_HOME}>Open seller dashboard</a>
        </DeskPanel>
      </div>

      <DeskPanel title="Account" class="profile-account">
        <div class="account-row">
          <span>
            <Show when={user()?.email} fallback="Signed in">Signed in as <strong>{user().email}</strong></Show>
          </span>
          <button class="btn ghost" type="button" onClick={signOutEverywhere}>Sign out</button>
        </div>
        <div class="account-row">
          <span id="price-unit-label">Card tiles show prices in</span>
          <div class="price-unit-toggle" role="group" aria-labelledby="price-unit-label">
            <button
              type="button"
              class={{ 'is-active': priceUnit() === 'local' }}
              aria-pressed={priceUnit() === 'local' ? 'true' : 'false'}
              onClick={() => setPriceUnit('local')}
            >
              Local currency
            </button>
            <button
              type="button"
              class={{ 'is-active': priceUnit() === 'pkn' }}
              aria-pressed={priceUnit() === 'pkn' ? 'true' : 'false'}
              onClick={() => setPriceUnit('pkn')}
            >
              PKN
            </button>
          </div>
        </div>
      </DeskPanel>

      <section class="danger-zone" aria-labelledby="danger-zone-title">
        <h2 id="danger-zone-title">Danger zone</h2>
        <div class="danger-row">
          <div>
            <strong>Delete all Pokoin listings</strong>
            <p>
              Removes every listing on your account across all TCGs, including CardTrader links.
              Your CardTrader stock itself is untouched.
            </p>
          </div>
          <WipeAllInventory
            onError={(text) => {
              setDangerError(text || '');
              if (text) setDangerMessage('');
            }}
            onMessage={(text) => {
              setDangerMessage(text || '');
              setDangerError('');
            }}
          />
        </div>
        <Show when={dangerMessage()}><p class="ct-connect-ok">{dangerMessage()}</p></Show>
        <Show when={dangerError()}><p class="ct-connect-err">{dangerError()}</p></Show>
      </section>
    </div>
  );
}

/** MyPokoin covers every game, so the mark is the Pokoin coin badge, not a Pokéball. */
function MyPokoinTile() {
  return (
    <a class="tile-cta mypokoin-logo-tile" href="/mypokoin" aria-label="MyPokoin">
      <img class="mypokoin-badge" src="/home/logo.png" alt="" width="72" height="72" />
      <strong class="mypokoin-logo" aria-hidden="true">
        <span class="mypokoin-my">My</span>
        <span class="mypokoin-word">Poko<span class="brand-i">ı</span>n</span>
      </strong>
    </a>
  );
}

/** Header only. Skips the signed-in desk so the gold tile can be checked without API calls. */
function ProfilePreview() {
  return (
    <div class="page desk profile-page">
      <p class="seller-preview-banner" role="status">{MYPOKOIN_PREVIEW_BANNER}</p>
      <section class="profile-hero">
        <PageHead
          kicker="Account"
          title="Preview Seller"
          meta="@preview-seller"
          lede="Your shop, listings, and payouts."
          leading={<Avatar seed="preview-seller" name="Preview Seller" size={88} />}
        >
          <div class="profile-mypokoin">
            <MyPokoinTile />
          </div>
        </PageHead>
        <MetricGrid>
          <Metric value="42" label="Cards owned" />
          <Metric value="7" label="Live listings" />
          <Metric value={formatPknNumber(12840)} label="Site PKN" />
          <Metric value="3.50" label="Chain PKN" hint="No wallet linked" />
        </MetricGrid>
      </section>
      <QuickTiles toShip={3} username="preview-seller" admin onNote={() => {}} />
    </div>
  );
}

/** /profile. The extension side panel frames it (D000040). */
export default function Profile() {
  document.title = 'Profile · Pokoin';
  const [params] = useSearchParams();
  return (
    <Show
      when={untrack(() => allowMypokoinPreview(params))}
      fallback={<SignedIn from="/profile"><ProfileDesk /></SignedIn>}
    >
      <ProfilePreview />
    </Show>
  );
}
