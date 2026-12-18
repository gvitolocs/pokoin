import { createEffect, createMemo, createSignal, For, Show } from 'solid-js';
import { useSearchParams } from '@solidjs/router';
import {
  createListing,
  fetchAllSellerListings,
  fetchSellerSettings,
  fetchSoldHistory,
  imageSrc,
  updateListing,
} from '@market/api.js';
import {
  extractRecoverableItems,
  recordSellerJob,
} from '@market/seller-power-tools.js';
import '@market/power-tools.css';
import { Alert, EmptyDesk } from '../components/Desk.jsx';
import { PtTableSkeleton } from '../components/PtSkeleton.jsx';
import SignedIn from '../components/SignedIn.jsx';
import StockNav from '../components/StockNav.jsx';
import { accountProfile } from '../stores/account.js';
import { authUid, authUser, getBearer } from '../stores/auth.js';
import { allowMypokoinPreview, MYPOKOIN_PREVIEW_BANNER, previewListings, previewSales } from './mypokoin-preview.js';

function CancelledRelistDesk(props) {
  const uid = () => String(authUid() || '');
  const [sales, setSales] = createSignal([]);
  const [listings, setListings] = createSignal([]);
  const [shipFrom, setShipFrom] = createSignal('DK');
  const [loading, setLoading] = createSignal(true);
  const [tab, setTab] = createSignal('all');
  const [selected, setSelected] = createSignal(new Set());
  const [priceOverrides, setPriceOverrides] = createSignal({});
  const [defaultLocation, setDefaultLocation] = createSignal('');
  const [relistedKeys, setRelistedKeys] = createSignal(new Set());

  const [busy, setBusy] = createSignal(false);
  const [progress, setProgress] = createSignal({ done: 0, total: 0 });
  const [error, setError] = createSignal('');
  const [notice, setNotice] = createSignal('');

  createEffect(
    () => (props.preview ? 'preview' : uid()),
    (id) => {
      if (id === 'preview') {
        const s = [
          ...previewSales(),
          {
            id: 'ord-cancel-991',
            status: 'cancelled',
            createdAt: '2026-12-14T11:00:00Z',
            items: [
              { cardId: 'c-mew', cardName: 'Mew ex', setName: 'Pokémon Card 151', collectorNumber: '151/165', condition: 'NM', language: 'EN', quantity: 1, pricePkn: 210, location: 'binder·2·4' },
              { cardId: 'c-pik', cardName: 'Pikachu', setName: 'Cosmic Eclipse', collectorNumber: '241/236', condition: 'NM', language: 'IT', quantity: 1, pricePkn: 480, location: 'megaevoluzionietb·4·12' },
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
          const [soldRes, listRes, settings] = await Promise.all([
            fetchSoldHistory(token).catch(() => []),
            fetchAllSellerListings(id, token).catch(() => []),
            fetchSellerSettings(token).catch(() => ({})),
          ]);
          if (cancelled) return;
          const soldList = Array.isArray(soldRes) ? soldRes : (Array.isArray(soldRes?.sales) ? soldRes.sales : (Array.isArray(soldRes?.orders) ? soldRes.orders : []));
          setSales(soldList);
          setListings(Array.isArray(listRes) ? listRes : []);
          const cc = String(settings?.shipFromCountry || settings?.country || '').trim().toUpperCase();
          if (/^[A-Z]{2}$/.test(cc) && cc !== 'EU') setShipFrom(cc);
        })
        .catch((err) => {
          if (!cancelled) setError(err.message || 'Could not load recoverable stock.');
        })
        .finally(() => {
          if (!cancelled) setLoading(false);
        });
      return () => { cancelled = true; };
    },
  );

  const recovered = createMemo(() => {
    const done = relistedKeys();
    const raw = extractRecoverableItems(sales(), listings());
    return {
      cancelled: raw.cancelled.filter((x) => !done.has(x.key)),
      paused: raw.paused.filter((x) => !done.has(x.key)),
      all: raw.all.filter((x) => !done.has(x.key)),
    };
  });

  const shown = createMemo(() => {
    const r = recovered();
    if (tab() === 'cancelled') return r.cancelled;
    if (tab() === 'paused') return r.paused;
    return r.all;
  });

  const priceFor = (item) => {
    const ov = priceOverrides()[item.key];
    return ov !== undefined && Number(ov) > 0 ? Math.round(Number(ov)) : item.originalPricePkn;
  };

  function toggleOne(key) {
    const next = new Set(selected());
    if (next.has(key)) next.delete(key);
    else next.add(key);
    setSelected(next);
  }

  async function relistItems(items) {
    if (!items.length || busy()) return;
    setError('');
    setNotice('');
    if (props.preview) {
      const nextDone = new Set(relistedKeys());
      for (const item of items) nextDone.add(item.key);
      setRelistedKeys(nextDone);
      setSelected(new Set());
      setNotice(`Preview mode: relisted ${items.length} items back into active stock.`);
      return;
    }

    const startedAt = Date.now();
    setBusy(true);
    setProgress({ done: 0, total: items.length });
    const errors = [];
    let succeeded = 0;
    const nextDone = new Set(relistedKeys());

    try {
      const token = await getBearer();
      const profile = accountProfile();
      const sellerName = profile?.username || profile?.displayName || authUser()?.displayName || 'Pokoin seller';

      for (let i = 0; i < items.length; i += 1) {
        const item = items[i];
        const pricePkn = priceFor(item);
        const loc = item.location || defaultLocation().trim();
        try {
          if (item.sourceKind === 'paused' && item.listingId) {
            await updateListing(item.listingId, {
              status: 'active',
              pricePkn,
              ...(loc ? { location: loc } : {}),
            }, token);
          } else {
            if (!item.cardId) throw new Error('Missing cardId on cancelled order item');
            await createListing({
              cardId: item.cardId,
              sellerName,
              sellerCountry: shipFrom(),
              shipFromCountry: shipFrom(),
              condition: item.condition || 'NM',
              language: item.language || 'EN',
              pricePkn,
              quantityAvailable: item.quantity,
              reverse: item.reverse === true,
              firstEdition: item.firstEdition === true,
              foilState: item.reverse ? 'reverse' : 'standard',
              location: loc,
              source: 'cancelled_relist',
            }, token);
          }
          nextDone.add(item.key);
          succeeded += 1;
        } catch (err) {
          errors.push(`${item.cardName}: ${err.message || 'failed'}`);
        }
        setProgress({ done: i + 1, total: items.length });
      }
      setRelistedKeys(nextDone);
      setSelected(new Set());
      recordSellerJob({
        kind: 'reservation',
        title: `Cancelled & Paused Relisting (${items.length} items)`,
        channel: 'Pokoin + CardTrader',
        total: items.length,
        succeeded,
        failed: errors.length,
        durationMs: Date.now() - startedAt,
        summary: `Restocked ${succeeded}/${items.length} items to active listings`,
        errors,
      });
      if (succeeded) setNotice(`Restocked ${succeeded} of ${items.length} items back to live inventory.`);
      if (errors.length) setError(`${errors.length} failed: ${errors.slice(0, 3).join(' · ')}`);
    } catch (err) {
      setError(err.message || 'Relisting failed.');
    } finally {
      setBusy(false);
    }
  }

  const totalValuePkn = createMemo(() => shown().reduce((s, x) => s + (priceFor(x) * x.quantity), 0));
  const selectedItems = createMemo(() => shown().filter((x) => selected().has(x.key)));

  return (
    <div class="page desk pt-page">
      <Show when={props.preview}>
        <p class="scan-preview-banner" role="status">{MYPOKOIN_PREVIEW_BANNER}</p>
      </Show>
      <StockNav
        title="Cancelled Relisting"
        lede="Recover cards from cancelled or refunded orders and resume paused stock in one click without losing location slots."
      >
        <a class="btn ghost" href="/sales">Sold history</a>
        <a class="btn ghost" href="/mypokoin">Listings</a>
      </StockNav>

      <Alert>{error()}</Alert>
      <Show when={notice()}>
        <div class="pt-note-ok" role="status">{notice()}</div>
      </Show>

      <div class="pt-summary">
        <div class="pt-stat is-warn">
          <strong>{recovered().cancelled.length}</strong>
          <span>From cancelled orders</span>
        </div>
        <div class="pt-stat">
          <strong>{recovered().paused.length}</strong>
          <span>Paused listings</span>
        </div>
        <div class="pt-stat is-gold">
          <strong>{totalValuePkn().toLocaleString('en-US')} PKN</strong>
          <span>Recoverable value</span>
        </div>
        <div class="pt-stat is-ok">
          <strong>{relistedKeys().size}</strong>
          <span>Restocked this session</span>
        </div>
      </div>

      <section class="pt-card">
        <div class="pt-card-head">
          <div class="pt-tabs">
            <button type="button" class={['pt-tab', { on: tab() === 'all' }]} onClick={() => setTab('all')}>
              All recoverable <b>{recovered().all.length}</b>
            </button>
            <button type="button" class={['pt-tab', { on: tab() === 'cancelled' }]} onClick={() => setTab('cancelled')}>
              Cancelled orders <b>{recovered().cancelled.length}</b>
            </button>
            <button type="button" class={['pt-tab', { on: tab() === 'paused' }]} onClick={() => setTab('paused')}>
              Paused listings <b>{recovered().paused.length}</b>
            </button>
          </div>
          <div class="pt-controls">
            <input
              class="pt-input"
              placeholder="Fallback box (if empty)"
              value={defaultLocation()}
              onInput={(e) => setDefaultLocation(e.currentTarget.value)}
            />
            <button type="button" class="btn ghost" onClick={() => setSelected(new Set(shown().map((x) => x.key)))}>
              Select all {shown().length}
            </button>
            <Show when={shown().length > 0}>
              <button
                type="button"
                class="btn"
                disabled={busy()}
                onClick={() => relistItems(selectedItems().length ? selectedItems() : shown())}
              >
                {busy()
                  ? `Relisting ${progress().done}/${progress().total}…`
                  : `Relist ${selectedItems().length || shown().length} items`}
              </button>
            </Show>
          </div>
        </div>

        <Show
          when={!loading() && shown().length > 0}
          fallback={
            <Show when={!loading()} fallback={<PtTableSkeleton cols={6} rows={6} label="Loading relist queue" />}>
              <EmptyDesk
                title="Nothing waiting to be relisted"
                lede="Cancelled order items and paused listings appear here automatically for 1-click recovery."
              />
            </Show>
          }
        >
          <div class="pt-table-wrap">
            <table class="pt-table">
              <thead>
                <tr>
                  <th style={{ width: '36px' }} />
                  <th>Card</th>
                  <th>Source</th>
                  <th>Location</th>
                  <th>Qty</th>
                  <th>Relist Price (PKN)</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                <For each={shown()}>
                  {(item) => {
                    const thumb = () => imageSrc({ id: item.cardId, name: item.cardName, imageUrl: item.imageUrl }, 'grid');
                    return (
                      <tr class={{ 'is-selected': selected().has(item.key) }}>
                        <td>
                          <input type="checkbox" checked={selected().has(item.key)} onChange={() => toggleOne(item.key)} aria-label={`Select ${item.cardName}`} />
                        </td>
                        <td>
                          <div class="pt-card-cell">
                            <Show when={thumb()}>
                              {(src) => <img class="pt-thumb" src={src()} alt="" loading="lazy" />}
                            </Show>
                            <div>
                              <div class="pt-card-title">{item.cardName}</div>
                              <div class="pt-card-sub">
                                {item.setName} {item.collectorNumber ? `· #${item.collectorNumber}` : ''} · {item.condition} · {item.language}
                              </div>
                            </div>
                          </div>
                        </td>
                        <td>
                          <span class={['pt-pill', item.sourceKind === 'cancelled' ? 'is-bad' : 'is-warn']}>
                            {item.reason}
                          </span>
                          <Show when={item.alreadyInStock > 0}>
                            <span class="pt-pill is-cyan" style={{ 'margin-left': '4px' }}>×{item.alreadyInStock} live</span>
                          </Show>
                        </td>
                        <td class="pt-mono">{item.location || defaultLocation() || '—'}</td>
                        <td class="pt-num">×{item.quantity}</td>
                        <td>
                          <input
                            class="pt-input"
                            style={{ width: '96px', height: '32px' }}
                            type="number"
                            min="1"
                            aria-label={`Relist price for ${item.cardName}`}
                            value={priceFor(item)}
                            onInput={(e) => setPriceOverrides((prev) => ({ ...prev, [item.key]: Number(e.currentTarget.value) || 0 }))}
                          />
                        </td>
                        <td>
                          <button type="button" class="btn ghost" disabled={busy()} onClick={() => relistItems([item])}>
                            Relist
                          </button>
                        </td>
                      </tr>
                    );
                  }}
                </For>
              </tbody>
            </table>
          </div>
        </Show>
      </section>
    </div>
  );
}

export default function CancelledRelist() {
  const [params] = useSearchParams();
  const preview = () => allowMypokoinPreview(params);
  return (
    <Show when={preview()} fallback={<SignedIn early from="/mypokoin/relist"><CancelledRelistDesk /></SignedIn>}>
      <CancelledRelistDesk preview />
    </Show>
  );
}
