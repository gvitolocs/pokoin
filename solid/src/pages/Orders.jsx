import { createEffect, createMemo, createSignal, For, onSettled, Show, untrack } from 'solid-js';
import { useLocation, useSearchParams } from '@solidjs/router';
import {
  cancelEurOrder,
  confirmMarketplaceDelivery,
  markMarketplaceShipped,
  reportMarketplaceProblem,
  revealMarketplaceShipping,
} from '@market/api.js';
import { estimatedDeliveryDate, optInFields, showReviewsOptIn } from '@market/google-reviews.js';
import {
  ORDER_CLOCK_MS,
  mergeOrders,
  orderFlags,
  orderItemsTitle,
  orderMoneyLabel,
  orderStamp,
  refundedLabel,
  sortOrdersByDate,
  watchOrders,
} from '@market/order-rows.js';
import {
  canResumePayment,
  filterOrdersByArchive,
  fulfillmentLabel,
  holdMinutesLeft,
  isSoldOrder,
  orderStatus,
  visibleOrders,
} from '@market/order-status.js';
import { trackJourney } from '@market/ux-journey.js';
import { Alert, DeskPanel, EmptyDesk, SkeletonThreads } from '../components/Desk.jsx';
import RequireSignIn from '../components/RequireSignIn.jsx';
import RowThumb from '../components/inventory/RowThumb.jsx';
import SalesHistoryPanel from '../components/orders/SalesHistoryPanel.jsx';
import StockNav from '../components/StockNav.jsx';
import { authUser, getBearer } from '../stores/auth.js';
import { settleCheckout } from '../stores/cart-actions.js';
import { allowMypokoinPreview, MYPOKOIN_PREVIEW_BANNER } from './mypokoin-preview.js';

function OrdersDesk(props) {
  const uid = () => String(authUser()?.uid || '');
  const [bought, setBought] = createSignal(null);
  const [sold, setSold] = createSignal(null);
  const [salesMetrics, setSalesMetrics] = createSignal([]);
  const [focusSaleId, setFocusSaleId] = createSignal('');
  const [error, setError] = createSignal('');
  const [busyId, setBusyId] = createSignal('');
  const [addresses, setAddresses] = createSignal({});
  const [trackingDraft, setTrackingDraft] = createSignal({});
  const [now, setNow] = createSignal(Date.now());
  const [archived, setArchived] = createSignal(false);
  const tab = () => props.tab || 'all';

  createEffect(uid, (id) => {
    if (!id) {
      setBought(null);
      setSold(null);
      return undefined;
    }
    const stopBuys = watchOrders(id, 'uid', {
      onRows: (rows) => {
        setBought(() => rows);
        setError('');
      },
      onError: (err) => setError(err.message || 'Orders failed.'),
    });
    const stopSales = watchOrders(id, 'sellerUids', {
      onRows: (rows) => setSold(() => rows),
      onError: (err) => setError(err.message || 'Orders failed.'),
    });
    return () => {
      stopBuys();
      stopSales();
    };
  });

  // Hold countdowns on unpaid EUR orders.
  onSettled(() => {
    const timer = setInterval(() => setNow(Date.now()), ORDER_CLOCK_MS);
    return () => clearInterval(timer);
  });

  // No checkout record on this browser: match the paid order's listings instead.
  createEffect(
    () => {
      const id = props.settleOrder;
      const order = id ? (bought() || []).find((row) => row.id === id) : null;
      return order || null;
    },
    (order) => {
      if (!order) return;
      const listingIds = (Array.isArray(order.items) ? order.items : [])
        .map((item) => String(item?.listingId || ''))
        .filter(Boolean);
      settleCheckout({ listingIds });
      props.onCartSettled();
    },
  );

  // Google Customer Reviews opt-in for the order Stripe just returned —
  // only that order, and only when something is actually mailed.
  createEffect(
    () => {
      const id = props.focusOrder;
      return id ? (bought() || []).find((row) => row.id === id) || null : null;
    },
    (order) => {
      if (!order || String(order.fulfillmentMode || '') === 'nft_only') return;
      showReviewsOptIn(optInFields({
        orderId: order.id,
        email: order.buyerEmail || untrack(authUser)?.email,
        deliveryCountry: order.shippingAddressCountryCode,
        estimatedDelivery: estimatedDeliveryDate({
          orderedAt: order.createdAt,
          shipments: order.shipments,
          toCountry: order.shippingAddressCountryCode,
        }),
      }));
    },
  );

  // Stripe's return only means the tab came back: the journey records the
  // checkout as completed when the webhook has actually paid the order. The
  // once-per-tab key is the order id, so reopening /orders?eur_session=… on the
  // same paid order stays quiet — and a remount of this component, which forgets
  // the local guard below, stays quiet too.
  let stripeTracked = '';
  createEffect(
    () => {
      const id = props.focusOrder;
      const order = id ? (bought() || []).find((row) => row.id === id) : null;
      return order && isSoldOrder(order) ? order.id : '';
    },
    (orderId) => {
      if (!orderId || stripeTracked === orderId) return;
      stripeTracked = orderId;
      trackJourney('checkout_completed', { type: 'stripe' }, { reportKey: `stripe:${orderId}` });
    },
  );

  const allRows = createMemo(() => {
    if (tab() === 'purchases') return sortOrdersByDate(bought() || []);
    return visibleOrders(mergeOrders(bought(), sold()), uid());
  });
  const rows = createMemo(() => filterOrdersByArchive(allRows(), archived()));
  const navMetrics = () => {
    if (tab() === 'sales') return salesMetrics();
    if (bought() == null && sold() == null) return [];
    return [
      { value: (bought() || []).length, label: 'Purchases' },
      { value: (sold() || []).length, label: 'Sales' },
      { value: allRows().length, label: tab() === 'purchases' ? 'Purchases' : 'Orders' },
    ];
  };

  async function run(orderId, fn) {
    setBusyId(orderId);
    setError('');
    try {
      const token = await getBearer();
      const result = await fn(token);
      if (result?.shippingAddress) {
        setAddresses((current) => ({ ...current, [orderId]: result.shippingAddress }));
      }
      if (result?.order?.trackingCode) {
        setTrackingDraft((current) => {
          const next = { ...current };
          delete next[orderId];
          return next;
        });
      }
    } catch (err) {
      setError(err.message || 'Order update failed.');
    } finally {
      setBusyId('');
    }
  }

  return (
    <div class="page desk mypokoin">
      <Show when={props.preview}>
        <p class="seller-preview-banner" role="status">{MYPOKOIN_PREVIEW_BANNER}</p>
      </Show>
      <StockNav
        title={tab() === 'sales' ? 'Sold history' : tab() === 'purchases' ? 'Purchases' : 'Orders'}
        lede={tab() === 'sales'
          ? 'Every card that sold on Pokoin and CardTrader, with tracking and refunds.'
          : 'Purchases and sales, with escrow still in progress.'}
        metrics={navMetrics()}
      >
        <div class="order-archive-toggle" role="tablist" aria-label="Order view">
          <button type="button" role="tab" class={{ on: tab() === 'all' }} aria-selected={tab() === 'all'} onClick={() => props.onTab('all')}>All</button>
          <button type="button" role="tab" class={{ on: tab() === 'purchases' }} aria-selected={tab() === 'purchases'} onClick={() => props.onTab('purchases')}>Purchases</button>
          <button type="button" role="tab" class={{ on: tab() === 'sales' }} aria-selected={tab() === 'sales'} onClick={() => props.onTab('sales')}>Sales</button>
        </div>
        <a class="btn ghost" href="/protection">Buyer protection</a>
        <a class="btn ghost" href="/cart">Cart</a>
      </StockNav>
      <Show when={tab() === 'sales'}>
        <SalesHistoryPanel
          preview={props.preview}
          focusSaleId={focusSaleId()}
          onMetrics={setSalesMetrics}
        />
      </Show>
      <Show when={tab() !== 'sales'}>
      <Alert>{error()}</Alert>
      <Show when={props.notice}><p class="desk-ok">{props.notice}</p></Show>
      <Show when={bought() == null && sold() == null && !error()}>
        <DeskPanel title="History"><SkeletonThreads rows={6} /></DeskPanel>
      </Show>
      <Show when={(bought() != null || sold() != null) && !allRows().length}>
        <EmptyDesk title={tab() === 'purchases' ? 'No purchases yet' : 'No orders yet'} lede="Checkout a native listing with site PKN or Stripe.">
          <a class="btn" href="/marketplace">Shop</a>
        </EmptyDesk>
      </Show>
      <Show when={allRows().length}>
        <DeskPanel
          flush
          title={`${rows().length} ${archived() ? 'archived ' : ''}order${rows().length === 1 ? '' : 's'}`}
          extra={(
            <div class="order-archive-toggle" role="group" aria-label="Order list">
              <button type="button" class={{ on: !archived() }} aria-pressed={!archived()} onClick={() => setArchived(false)}>Live</button>
              <button type="button" class={{ on: archived() }} aria-pressed={archived()} onClick={() => setArchived(true)}>Archived</button>
            </div>
          )}
        >
          <div class="thread-list">
            <For
              each={rows()}
              fallback={(
                <p class="page-lede" style={{ padding: '1rem' }}>
                  {archived()
                    ? 'No archived orders — expired or cancelled checkouts land here.'
                    : 'No live orders right now.'}
                </p>
              )}
            >
              {(row) => {
                const flags = () => orderFlags(row, uid());
                const status = () => orderStatus(row);
                const step = () => fulfillmentLabel(row);
                const resumable = () => flags().buyer && canResumePayment(row, now());
                const address = () => addresses()[row.id];
                const tracking = () => trackingDraft()[row.id] ?? row.trackingCode ?? '';
                const sellerNeedsShip = () => flags().seller && (flags().escrow || (flags().eur && flags().paid)) && !flags().shipped;
                return (
                  <article class={['thread order-row', { 'is-focus': props.focusOrder === row.id }]}>
                    <Show when={row.items?.[0]}>
                      {(item) => (
                        <RowThumb row={{
                          cardId: item().cardId || item().card?.id,
                          cardName: item().cardName || item().card?.name,
                          cardImageUrl: item().imageUrl || item().card?.imageUrl || '',
                        }} />
                      )}
                    </Show>
                    <span class="thread-main">
                      <strong class="thread-title">
                        {orderItemsTitle(row)}
                        {' '}
                        <span class={`pill order-pill is-${status().tone}`}>{status().label}</span>
                      </strong>
                      <Show when={row.items?.[0]?.setName || row.items?.[0]?.collectorNumber}>
                        <span class="thread-meta">
                          {[row.items[0].setName, row.items[0].collectorNumber ? `#${row.items[0].collectorNumber}` : ''].filter(Boolean).join(' · ')}
                        </span>
                      </Show>
                      <span class="thread-meta">
                        {flags().buyer ? 'Bought' : 'Sold'}
                        {step() ? ` · ${step()}` : ''}
                        {' · '}
                        {orderMoneyLabel(row)}
                        {refundedLabel(row, flags().refunded)}
                        {' · '}
                        {orderStamp(row.createdAt) || '—'}
                        {' · '}
                        <span class="order-id">{row.id}</span>
                      </span>
                      <Show when={row.trackingCode}>
                        <span class="thread-meta">Tracking {row.trackingCode}</span>
                      </Show>
                      <Show when={resumable()}>
                        <span class="thread-meta">
                          Cards held for you for {holdMinutesLeft(row, now())} more min. Not charged until you pay.
                        </span>
                      </Show>
                      <Show when={flags().buyer && flags().nothingCharged}>
                        <span class="thread-meta">Nothing was charged. The cards went back on sale.</span>
                      </Show>
                      <Show when={address()}>
                        {(a) => (
                          <span class="thread-meta">
                            Ship to {a().fullName}, {a().addressLine1}, {a().postalCode} {a().city}, {a().countryCode}
                          </span>
                        )}
                      </Show>
                      <Show when={sellerNeedsShip()}>
                        <label class="order-tracking-field">
                          Tracking code
                          <input
                            value={tracking()}
                            onInput={(event) => setTrackingDraft((current) => ({
                              ...current,
                              [row.id]: event.target.value,
                            }))}
                            placeholder="Carrier tracking number"
                            autocomplete="off"
                          />
                        </label>
                      </Show>
                    </span>
                    <span class="order-actions">
                      <Show when={resumable()}>
                        <a class="btn" href={row.stripeCheckoutUrl}>Pay now</a>
                      </Show>
                      <Show when={flags().buyer && row.paymentStatus === 'pending_stripe'}>
                        <button
                          class="btn ghost"
                          type="button"
                          disabled={busyId() === row.id}
                          onClick={() => run(row.id, (token) => cancelEurOrder(row.id, token))}
                        >
                          Cancel
                        </button>
                      </Show>
                      <Show when={flags().seller && (flags().paid || flags().escrow)}>
                        <button
                          class="btn ghost"
                          type="button"
                          onClick={() => {
                            setFocusSaleId(row.id);
                            props.onTab('sales');
                          }}
                        >
                          Refund
                        </button>
                      </Show>
                      <Show when={flags().buyer && (flags().escrow || (flags().eur && flags().paid))}>
                        <button
                          class="btn"
                          type="button"
                          disabled={busyId() === row.id || row.fulfillmentStatus === 'delivered' || row.paymentStatus === 'released'}
                          onClick={() => run(row.id, (token) => confirmMarketplaceDelivery(row.id, token))}
                        >
                          Confirm delivery
                        </button>
                      </Show>
                      <Show when={sellerNeedsShip()}>
                        <button
                          class="btn ghost"
                          type="button"
                          disabled={busyId() === row.id || !String(tracking()).trim()}
                          onClick={() => run(row.id, (token) => markMarketplaceShipped(row.id, token, {
                            trackingCode: String(tracking()).trim(),
                          }))}
                        >
                          Mark shipped
                        </button>
                      </Show>
                      <Show when={flags().seller && flags().eur && (flags().paid || flags().escrow) && !address()}>
                        <button
                          class="btn ghost"
                          type="button"
                          disabled={busyId() === row.id}
                          onClick={() => run(row.id, (token) => revealMarketplaceShipping(row.id, token))}
                        >
                          Show address
                        </button>
                      </Show>
                      <Show when={flags().buyer && flags().escrow && !flags().open}>
                        <button
                          class="btn ghost"
                          type="button"
                          disabled={busyId() === row.id}
                          onClick={() => run(row.id, (token) => reportMarketplaceProblem({
                            orderId: row.id,
                            reason: flags().shipped ? 'not_as_described' : 'not_shipped',
                          }, token))}
                        >
                          Report a problem
                        </button>
                      </Show>
                    </span>
                  </article>
                );
              }}
            </For>
          </div>
        </DeskPanel>
      </Show>
      </Show>
    </div>
  );
}

/** /orders (and /sales): unified purchases, escrow orders, and sold history. */
export default function Orders() {
  const location = useLocation();
  const [params, setSearchParams] = useSearchParams();
  const [notice, setNotice] = createSignal('');
  const [focusOrder, setFocusOrder] = createSignal('');
  // Order whose cart rows still need removing once its Firestore doc arrives.
  const [settleOrder, setSettleOrder] = createSignal('');
  let settledSession = '';

  const tab = () => {
    const raw = String(params.tab || '').toLowerCase();
    if (raw === 'purchases' || raw === 'bought') return 'purchases';
    if (raw === 'sales' || raw === 'sold') return 'sales';
    if (/^\/sales(?:\/|$)/.test(location.pathname)) return 'sales';
    return 'all';
  };
  const setTab = (next) => {
    setSearchParams({ tab: next === 'all' ? undefined : next }, { replace: true });
  };

  createEffect(tab, (active) => {
    document.title = active === 'sales'
      ? 'Sold history · Pokoin'
      : active === 'purchases'
        ? 'Purchases · Pokoin'
        : 'Orders · Pokoin';
  });

  // Back from Stripe (?eur_session=…&order=…): the cards are held for this
  // order, so its cart rows go (unticked rows stay). "Paid" shows once
  // Stripe's webhook confirms — the row updates live.
  createEffect(
    () => {
      const sp = new URLSearchParams(location.search);
      return [String(sp.get('eur_session') || '').trim(), String(sp.get('order') || '').trim()];
    },
    ([eurSession, returnedOrder]) => {
      if (!eurSession || settledSession === eurSession) return;
      settledSession = eurSession;
      if (!settleCheckout() && returnedOrder) setSettleOrder(returnedOrder);
      setFocusOrder(returnedOrder);
      setNotice('Payment submitted. The order turns Paid as soon as Stripe confirms it.');
      setSearchParams({ eur_session: undefined, order: undefined }, { replace: true });
    },
  );

  const preview = () => untrack(() => allowMypokoinPreview(params));

  return (
    <Show
      when={preview()}
      fallback={(
        <RequireSignIn>
          <OrdersDesk
            tab={tab()}
            onTab={setTab}
            notice={notice()}
            focusOrder={focusOrder()}
            settleOrder={settleOrder()}
            onCartSettled={() => setSettleOrder('')}
          />
        </RequireSignIn>
      )}
    >
      <OrdersDesk
        preview
        tab={tab()}
        onTab={setTab}
        notice={notice()}
        focusOrder={focusOrder()}
        settleOrder={settleOrder()}
        onCartSettled={() => setSettleOrder('')}
      />
    </Show>
  );
}
