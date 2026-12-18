import { createEffect, createMemo, createSignal, For, Show } from 'solid-js';
import { useSearchParams } from '@solidjs/router';
import {
  fetchAllSellerListings,
  fetchSoldHistory,
  imageSrc,
  markMarketplaceShipped,
  revealMarketplaceShipping,
} from '@market/api.js';
import {
  buildFulfilmentPipeline,
  buildPickingWave,
  readFulfilmentState,
  recordSellerJob,
  saveFulfilmentState,
} from '@market/seller-power-tools.js';
import '@market/power-tools.css';
import { Alert, EmptyDesk } from '../components/Desk.jsx';
import { PtTableSkeleton } from '../components/PtSkeleton.jsx';
import SignedIn from '../components/SignedIn.jsx';
import StockNav from '../components/StockNav.jsx';
import { authUid, getBearer } from '../stores/auth.js';
import { allowMypokoinPreview, MYPOKOIN_PREVIEW_BANNER, previewListings, previewSales } from './mypokoin-preview.js';

const STAGES = [
  { id: 'to_pick', label: '1. To Pick' },
  { id: 'wave', label: '2. Wave Pick List' },
  { id: 'packed', label: '3. Packed' },
  { id: 'shipped', label: '4. Shipped' },
  { id: 'completed', label: 'Completed' },
];

function FulfilmentPipelineDesk(props) {
  const uid = () => String(authUid() || '');
  const [sales, setSales] = createSignal([]);
  const [listings, setListings] = createSignal([]);
  const [loading, setLoading] = createSignal(true);
  const [stage, setStage] = createSignal('wave');
  const [state, setState] = createSignal(readFulfilmentState());
  const [trackingMap, setTrackingMap] = createSignal({});
  const [addressMap, setAddressMap] = createSignal({});
  const [busyId, setBusyId] = createSignal('');
  const [error, setError] = createSignal('');
  const [notice, setNotice] = createSignal('');

  createEffect(
    () => (props.preview ? 'preview' : uid()),
    (id) => {
      if (id === 'preview') {
        const s = [
          ...previewSales(),
          {
            id: 'ord-wave-101',
            status: 'paid',
            buyerName: 'Marco R.',
            createdAt: '2026-12-15T14:20:00Z',
            items: [
              { cardId: 'snorlax-1', cardName: 'Snorlax', setName: 'Pokémon Card 151', collectorNumber: '181/165', condition: 'NM', language: 'EN', quantity: 1, location: 'binder·1·1' },
              { cardId: 'zard-1', cardName: 'Charizard', setName: 'Base Set', collectorNumber: '4/102', condition: 'SP', language: 'EN', quantity: 1, location: 'box1·4' },
            ],
          },
          {
            id: 'ord-wave-102',
            status: 'paid',
            buyerName: 'Sofia K.',
            createdAt: '2026-12-15T18:05:00Z',
            items: [
              { cardId: 'mewtwo-1', cardName: 'Mewtwo', setName: 'Base Set', collectorNumber: '10/102', condition: 'NM', language: 'JP', quantity: 2, location: 'binder·1·2' },
            ],
          },
        ];
        setSales(s);
        setListings(previewListings());
        setLoading(false);
        return undefined;
      }
      if (!id) return undefined;
      let cancelled = false;
      setLoading(true);
      getBearer()
        .then(async (token) => {
          const [soldRes, listRes] = await Promise.all([
            fetchSoldHistory(token).catch(() => []),
            fetchAllSellerListings(id, token).catch(() => []),
          ]);
          if (cancelled) return;
          const soldList = Array.isArray(soldRes) ? soldRes : (Array.isArray(soldRes?.sales) ? soldRes.sales : (Array.isArray(soldRes?.orders) ? soldRes.orders : []));
          setSales(soldList);
          setListings(Array.isArray(listRes) ? listRes : []);
        })
        .catch((err) => {
          if (!cancelled) setError(err.message || 'Could not load fulfilment orders.');
        })
        .finally(() => {
          if (!cancelled) setLoading(false);
        });
      return () => { cancelled = true; };
    },
  );

  function updateState(patch) {
    setState((prev) => {
      const next = { ...prev, ...patch };
      saveFulfilmentState(next);
      return next;
    });
  }

  const pipeline = createMemo(() => buildFulfilmentPipeline(sales(), state().packedOrders || {}));
  const invByCard = createMemo(() => {
    const m = new Map();
    for (const r of listings()) {
      const cid = String(r.cardId || r.card_id || '');
      if (cid && !m.has(cid)) m.set(cid, r);
    }
    return m;
  });
  const pickWave = createMemo(() => buildPickingWave(pipeline().to_pick, invByCard()));
  const pickedCount = createMemo(() => pickWave().filter((w) => state().pickedKeys?.[w.pickKey]).length);

  function togglePick(pickKey) {
    const next = { ...(state().pickedKeys || {}), [pickKey]: !state().pickedKeys?.[pickKey] };
    updateState({ pickedKeys: next });
  }

  function markOrderPacked(orderId, packed = true) {
    const next = { ...(state().packedOrders || {}) };
    if (packed) next[orderId] = true;
    else delete next[orderId];
    updateState({ packedOrders: next });
    setNotice(packed ? `Order ${orderId.slice(0, 8)} moved to Packed.` : `Order ${orderId.slice(0, 8)} moved back to To Pick.`);
  }

  function moveFullyPickedToPacked() {
    const picked = state().pickedKeys || {};
    const nextPacked = { ...(state().packedOrders || {}) };
    let moved = 0;
    for (const ord of pipeline().to_pick) {
      const id = String(ord.id || ord.orderId || '');
      const ordItems = pickWave().filter((w) => w.orderId === id);
      if (ordItems.length && ordItems.every((w) => picked[w.pickKey])) {
        nextPacked[id] = true;
        moved += 1;
      }
    }
    if (moved) {
      updateState({ packedOrders: nextPacked });
      setNotice(`Moved ${moved} fully picked order(s) to Packed.`);
    } else {
      setNotice('Check off all items in at least one order first.');
    }
  }

  async function revealAddress(orderId) {
    if (props.preview) {
      setAddressMap((prev) => ({ ...prev, [orderId]: 'Preview Buyer · Via Roma 42, 20121 Milano IT' }));
      return;
    }
    setBusyId(orderId);
    setError('');
    try {
      const token = await getBearer();
      const res = await revealMarketplaceShipping(orderId, token);
      const addr = res?.address || res?.shippingAddress || res;
      const line = typeof addr === 'string'
        ? addr
        : [addr?.name, addr?.line1, addr?.line2, `${addr?.postalCode || ''} ${addr?.city || ''}`.trim(), addr?.country].filter(Boolean).join(' · ');
      setAddressMap((prev) => ({ ...prev, [orderId]: line || 'Address revealed (see Orders)' }));
    } catch (err) {
      setError(err.message || 'Could not reveal buyer shipping address.');
    } finally {
      setBusyId('');
    }
  }

  async function shipOrder(order) {
    const orderId = String(order.id || order.orderId || '');
    const trackingCode = String(trackingMap()[orderId] || '').trim();
    setError('');
    setNotice('');
    if (props.preview) {
      setSales((prev) => prev.map((s) => (String(s.id || s.orderId) === orderId ? { ...s, status: 'shipped', trackingCode: trackingCode || 'PRE-TRK-01' } : s)));
      setNotice(`Preview mode: marked order ${orderId.slice(0, 8)} shipped.`);
      return;
    }
    setBusyId(orderId);
    try {
      const token = await getBearer();
      await markMarketplaceShipped(orderId, token, { trackingCode });
      setSales((prev) => prev.map((s) => (String(s.id || s.orderId) === orderId ? { ...s, status: 'shipped', trackingCode } : s)));
      recordSellerJob({
        kind: 'reservation',
        title: `Order Shipped · ${orderId.slice(0, 10)}`,
        channel: order.source || 'Pokoin',
        total: 1,
        succeeded: 1,
        failed: 0,
        summary: trackingCode ? `Marked shipped (tracking ${trackingCode})` : 'Marked shipped',
      });
      setNotice(`Order ${orderId.slice(0, 8)} marked shipped.`);
    } catch (err) {
      setError(err.message || 'Could not mark order as shipped.');
    } finally {
      setBusyId('');
    }
  }

  const stageOrders = createMemo(() => {
    const p = pipeline();
    if (stage() === 'to_pick') return p.to_pick;
    if (stage() === 'packed') return p.packed;
    if (stage() === 'shipped') return p.shipped;
    if (stage() === 'completed') return p.completed;
    return p.to_pick;
  });

  return (
    <div class="page desk pt-page">
      <Show when={props.preview}>
        <p class="scan-preview-banner" role="status">{MYPOKOIN_PREVIEW_BANNER}</p>
      </Show>
      <StockNav
        title="Fulfilment Pipeline"
        lede="Location-sorted wave picking, packing slips, buyer address reveal, and 1-click tracking dispatch across all seller orders."
      >
        <a class="btn ghost pt-no-print" href="/mypokoin/zero">CT Zero</a>
        <button type="button" class="btn ghost pt-no-print" onClick={() => window.print()}>Print Pick / Slip</button>
      </StockNav>

      <Alert>{error()}</Alert>
      <Show when={notice()}>
        <div class="pt-note-ok" role="status">{notice()}</div>
      </Show>

      <div class="pt-summary">
        <div class="pt-stat is-gold">
          <strong>{pipeline().to_pick.length}</strong>
          <span>To Pick ({pickWave().length} lines)</span>
        </div>
        <div class="pt-stat is-warn">
          <strong>{pipeline().packed.length}</strong>
          <span>Packed & ready to ship</span>
        </div>
        <div class="pt-stat is-ok">
          <strong>{pipeline().shipped.length}</strong>
          <span>Shipped</span>
        </div>
        <div class="pt-stat">
          <strong>{pipeline().completed.length}</strong>
          <span>Completed</span>
        </div>
      </div>

      <section class="pt-card">
        <div class="pt-card-head pt-no-print">
          <div class="pt-tabs">
            <For each={STAGES}>
              {(s) => {
                const count = () => {
                  if (s.id === 'wave') return `${pickedCount()}/${pickWave().length}`;
                  return pipeline()[s.id]?.length ?? 0;
                };
                return (
                  <button type="button" class={['pt-tab', { on: stage() === s.id }]} onClick={() => setStage(s.id)}>
                    <span>{s.label}</span>
                    <b>{count()}</b>
                  </button>
                );
              }}
            </For>
          </div>
          <Show when={stage() === 'wave' && pickWave().length > 0}>
            <button type="button" class="btn" onClick={moveFullyPickedToPacked}>
              Move picked orders → Packed
            </button>
          </Show>
        </div>

        <Show when={stage() === 'wave'}>
          <Show
            when={!loading() && pickWave().length > 0}
            fallback={
              <Show when={!loading()} fallback={<PtTableSkeleton cols={6} rows={6} label="Loading picking wave" />}>
                <EmptyDesk title="No cards waiting to pick" lede="Paid unshipped orders automatically populate this location-sorted picking wave." />
              </Show>
            }
          >
            <div class="pt-table-wrap">
              <table class="pt-table">
                <thead>
                  <tr>
                    <th style={{ width: '36px' }}>Pick</th>
                    <th>Location (Box → Stack → Slot)</th>
                    <th>Card</th>
                    <th>Qty</th>
                    <th>Order / Buyer</th>
                  </tr>
                </thead>
                <tbody>
                  <For each={pickWave()}>
                    {(item) => {
                      const isPicked = () => Boolean(state().pickedKeys?.[item.pickKey]);
                      const thumb = () => imageSrc({ id: item.cardId, name: item.cardName, imageUrl: item.imageUrl }, 'grid');
                      return (
                        <tr class={{ 'is-picked': isPicked() }}>
                          <td>
                            <input
                              type="checkbox"
                              checked={isPicked()}
                              onChange={() => togglePick(item.pickKey)}
                              aria-label={`Mark ${item.cardName} picked`}
                            />
                          </td>
                          <td>
                            <span class={['pt-pill pt-mono', item.location ? 'is-gold' : '']}>
                              {item.location || 'No location'}
                            </span>
                          </td>
                          <td>
                            <div class="pt-card-cell">
                              <Show when={thumb()}>
                                {(src) => <img class="pt-thumb" src={src()} alt="" loading="lazy" />}
                              </Show>
                              <div>
                                <div class="pt-card-title">{item.cardName}</div>
                                <div class="pt-card-sub">{item.setName} {item.collectorNumber ? `· #${item.collectorNumber}` : ''} · {item.condition} · {item.language}</div>
                              </div>
                            </div>
                          </td>
                          <td class="pt-num"><strong>×{item.quantity}</strong></td>
                          <td>
                            <div class="pt-card-title">{item.buyer}</div>
                            <div class="pt-card-sub pt-mono">{item.orderId.slice(0, 12)}</div>
                          </td>
                        </tr>
                      );
                    }}
                  </For>
                </tbody>
              </table>
            </div>
          </Show>
        </Show>

        <Show when={stage() !== 'wave'}>
          <Show
            when={!loading() && stageOrders().length > 0}
            fallback={
              <Show when={!loading()} fallback={<PtTableSkeleton cols={6} rows={6} label="Loading orders" />}>
                <EmptyDesk title="No orders in this stage" lede="Switch tabs above to inspect other pipeline stages." />
              </Show>
            }
          >
            <div class="pt-table-wrap">
              <table class="pt-table">
                <thead>
                  <tr>
                    <th>Order</th>
                    <th>Buyer & Address</th>
                    <th>Items</th>
                    <th>Tracking</th>
                    <th class="pt-no-print">Actions</th>
                  </tr>
                </thead>
                <tbody>
                  <For each={stageOrders()}>
                    {(ord) => {
                      const id = String(ord.id || ord.orderId || '');
                      const count = Array.isArray(ord.items) ? ord.items.reduce((s, x) => s + (Number(x.quantity) || 1), 0) : (Number(ord.quantity) || 1);
                      return (
                        <tr>
                          <td>
                            <div class="pt-card-title pt-mono">{id.slice(0, 14) || 'Order'}</div>
                            <div class="pt-card-sub">{String(ord.createdAt || ord.date || '').slice(0, 10)}</div>
                          </td>
                          <td>
                            <div class="pt-card-title">{ord.buyerName || ord.buyerUsername || 'Buyer'}</div>
                            <Show
                              when={addressMap()[id]}
                              fallback={(
                                <button
                                  type="button"
                                  class="pt-tab pt-no-print"
                                  style={{ 'margin-top': '4px', padding: '3px 9px', 'font-size': '11.5px' }}
                                  disabled={busyId() === id}
                                  onClick={() => revealAddress(id)}
                                >
                                  Reveal shipping address
                                </button>
                              )}
                            >
                              {(addr) => <div class="pt-card-sub">{addr()}</div>}
                            </Show>
                          </td>
                          <td class="pt-num">{count} {count === 1 ? 'card' : 'cards'}</td>
                          <td>
                            <Show
                              when={stage() === 'to_pick' || stage() === 'packed'}
                              fallback={<span class="pt-mono">{ord.trackingCode || '—'}</span>}
                            >
                              <input
                                class="pt-input"
                                style={{ width: '165px', height: '32px' }}
                                placeholder="Tracking code…"
                                value={trackingMap()[id] || ord.trackingCode || ''}
                                onInput={(e) => setTrackingMap((prev) => ({ ...prev, [id]: e.currentTarget.value }))}
                              />
                            </Show>
                          </td>
                          <td class="pt-no-print">
                            <div class="pt-controls">
                              <Show when={stage() === 'to_pick'}>
                                <button type="button" class="btn ghost" onClick={() => markOrderPacked(id, true)}>Mark packed</button>
                              </Show>
                              <Show when={stage() === 'packed'}>
                                <button type="button" class="btn ghost" onClick={() => markOrderPacked(id, false)}>Unpack</button>
                              </Show>
                              <Show when={stage() === 'to_pick' || stage() === 'packed'}>
                                <button type="button" class="btn" disabled={busyId() === id} onClick={() => shipOrder(ord)}>
                                  {busyId() === id ? 'Saving…' : 'Mark shipped'}
                                </button>
                              </Show>
                            </div>
                          </td>
                        </tr>
                      );
                    }}
                  </For>
                </tbody>
              </table>
            </div>
          </Show>
        </Show>
      </section>
    </div>
  );
}

export default function FulfilmentPipeline() {
  const [params] = useSearchParams();
  const preview = () => allowMypokoinPreview(params);
  return (
    <Show when={preview()} fallback={<SignedIn early from="/mypokoin/fulfilment"><FulfilmentPipelineDesk /></SignedIn>}>
      <FulfilmentPipelineDesk preview />
    </Show>
  );
}
