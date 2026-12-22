import { createSignal, For, onSettled, Show } from 'solid-js';
import { fetchPriceDropAlerts, submitPriceDropAlerts } from '@market/api.js';
import { formatFiatFromPkn, formatPkn } from '@market/pkn.js';
import { buyerCurrency } from '../stores/buyer.js';

const PENDING = 'pending';
const KEPT = 'kept';
const RESTORED = 'restored';
const PREVIEW_LIMIT = 6;

function statusOf(row) {
  const raw = String(row?.status || '').trim().toLowerCase();
  if (raw === KEPT || raw === 'keep') return KEPT;
  if (raw === RESTORED || raw === 'restore') return RESTORED;
  return PENDING;
}

function normalizeAlert(row) {
  const id = String(row?.id || row?.alertId || '').trim();
  return {
    id,
    batchId: String(row?.batchId || row?.batch_id || ''),
    listingId: String(row?.listingId || row?.listing_id || ''),
    groupName: String(row?.groupName || row?.group_name || ''),
    strategyName: String(row?.strategyName || row?.strategy_name || ''),
    cardId: String(row?.cardId || row?.card_id || ''),
    game: String(row?.game || row?.marketplace_game || 'pokemon'),
    cardName: String(row?.cardName || row?.name || ''),
    setName: String(row?.setName || row?.set || ''),
    condition: String(row?.condition || ''),
    language: String(row?.language || ''),
    cardImageUrl: String(row?.cardImageUrl || row?.imageUrl || ''),
    oldPricePkn: Number(row?.oldPricePkn ?? row?.old_price_pkn ?? 0) || 0,
    newPricePkn: Number(row?.newPricePkn ?? row?.new_price_pkn ?? 0) || 0,
    dropPct: Number(row?.dropPct ?? row?.drop_pct ?? 0) || 0,
    status: statusOf(row),
  };
}

function formatPrice(pkn, currency) {
  if (!Number.isFinite(pkn) || pkn <= 0) return '—';
  const cur = currency || 'EUR';
  return formatFiatFromPkn(pkn, cur) || formatPkn(pkn) || `${pkn} PKN`;
}

/**
 * Interactive >=10% daily price-drop alert inside a Poko chat bubble.
 * Shows every listing lowered >=10% by daily repricing with 1-click Keep
 * (stay in group at new price) or Restore old price (reverts price, syncs
 * back to CardTrader, and pauses auto-repricing for that listing).
 */
export default function PokoPriceDropAlertCard(props) {
  const batchId = () => String(props.event?.metadata?.batchId || props.event?.turnId || props.event?.id || '');
  const [items, setItems] = createSignal(
    (props.event?.metadata?.items || []).map(normalizeAlert).filter((row) => row.id),
  );
  const [busy, setBusy] = createSignal('');
  const [error, setError] = createSignal('');
  const [showAll, setShowAll] = createSignal(false);

  const pendingItems = () => items().filter((row) => row.status === PENDING);
  const visibleItems = () => (showAll() ? items() : items().slice(0, PREVIEW_LIMIT));
  const hiddenCount = () => Math.max(0, items().length - PREVIEW_LIMIT);
  const currency = () => buyerCurrency() || 'EUR';

  onSettled(() => {
    (async () => {
      if (!props.signedIn?.()) return;
      try {
        const token = await props.getBearer?.();
        if (!token) return;
        const payload = await fetchPriceDropAlerts(token, { status: 'all', batchId: batchId() });
        const live = (Array.isArray(payload?.alerts) ? payload.alerts : [])
          .map(normalizeAlert)
          .filter((row) => row.id);
        if (!live.length) return;
        const byId = new Map(live.map((row) => [row.id, row.status]));
        const preview = items().map((row) => ({
          ...row,
          status: byId.get(row.id) || row.status,
        }));
        const seen = new Set(preview.map((row) => row.id));
        const rest = live.filter((row) => !seen.has(row.id));
        setItems([...preview, ...rest]);
        if (Number.isFinite(Number(payload?.pendingCount))) {
          props.onUpdated?.(Number(payload.pendingCount));
        }
      } catch (_) {
        /* fallback to prompt metadata preview */
      }
    })();
  });

  async function submit(body, key) {
    const token = await props.getBearer?.();
    if (!token) throw new Error('Sign in to review price drops.');
    setBusy(key);
    setError('');
    try {
      const result = await submitPriceDropAlerts(body, token);
      const updatedMap = new Map(
        (Array.isArray(result?.updated) ? result.updated : [])
          .map((row) => [String(row?.alertId || ''), statusOf(row)])
          .filter(([id]) => Boolean(id)),
      );
      if (updatedMap.size) {
        setItems((current) => current.map((row) => (
          updatedMap.has(row.id) ? { ...row, status: updatedMap.get(row.id) } : row
        )));
      }
      const failed = Array.isArray(result?.failed) ? result.failed : [];
      if (failed.length) {
        const firstErr = failed.find((row) => row?.error)?.error;
        setError(firstErr || `${failed.length} listing(s) could not be updated; try again.`);
      }
      if (Number.isFinite(Number(result?.pendingCount))) {
        props.onUpdated?.(Number(result.pendingCount));
      }
      return result;
    } finally {
      setBusy('');
    }
  }

  async function act(row, action) {
    try {
      await submit({ decisions: [{ alertId: row.id, action }] }, row.id);
    } catch (err) {
      setError(err?.message || 'Could not update that listing.');
    }
  }

  async function actAll(action) {
    try {
      const payload = { applyToAllPending: action };
      if (batchId()) payload.batchId = batchId();
      await submit(payload, 'all');
    } catch (err) {
      setError(err?.message || 'Could not apply bulk action.');
    }
  }

  return (
    <div class="poko-sync-card poko-drop-card">
      <div class="poko-sync-head">
        <strong>Price drop alert (≥10%)</strong>
        <Show
          when={pendingItems().length}
          fallback={<span class="poko-sync-pill is-done">All reviewed</span>}
        >
          <span class="poko-sync-pill is-drop">{pendingItems().length} to review</span>
        </Show>
      </div>
      <Show when={pendingItems().length >= 2}>
        <div class="poko-sync-bulk">
          <button
            type="button"
            disabled={Boolean(busy())}
            onClick={() => actAll('keep')}
          >
            {busy() === 'all' ? '…' : 'Keep all new prices'}
          </button>
          <button
            type="button"
            class="poko-drop-restore-btn"
            disabled={Boolean(busy())}
            onClick={() => actAll('restore')}
          >
            {busy() === 'all' ? '…' : 'Restore all old prices'}
          </button>
        </div>
      </Show>
      <Show when={error()}><p class="poko-sync-error" role="alert">{error()}</p></Show>
      <ul class="poko-sync-list">
        <For each={visibleItems()}>
          {(row) => {
            const meta = [row.setName, row.condition, row.language, row.groupName].filter(Boolean).join(' · ');
            const pctText = `-${Number(row.dropPct || 0).toFixed(1)}%`;
            return (
              <li class="poko-sync-row">
                <Show when={row.cardImageUrl}>
                  <img class="poko-sync-thumb" src={row.cardImageUrl} alt="" loading="lazy" />
                </Show>
                <span class="poko-sync-copy">
                  <strong>{row.cardName || 'Listing'}</strong>
                  <em>{meta}</em>
                  <span class="poko-drop-prices">
                    <span class="poko-drop-old">{formatPrice(row.oldPricePkn, currency())}</span>
                    <span class="poko-drop-arrow" aria-hidden="true">→</span>
                    <strong class="poko-drop-new">{formatPrice(row.newPricePkn, currency())}</strong>
                    <span class="poko-drop-pct">{pctText}</span>
                  </span>
                </span>
                <Show
                  when={row.status === PENDING}
                  fallback={(
                    <span class="poko-sync-actions is-decided">
                      <span
                        class={['poko-sync-pill', { 'is-done': row.status === KEPT || row.status === RESTORED }]}
                        title={row.status === RESTORED ? 'Old price restored and removed from auto-daily group' : undefined}
                      >
                        {row.status === RESTORED ? 'Restored' : 'Kept'}
                      </span>
                      <Show when={row.status === KEPT}>
                        <button
                          type="button"
                          class="poko-sync-change"
                          disabled={Boolean(busy())}
                          onClick={() => act(row, 'restore')}
                        >
                          Restore
                        </button>
                      </Show>
                    </span>
                  )}
                >
                  <span class="poko-sync-actions">
                    <button
                      type="button"
                      disabled={Boolean(busy())}
                      onClick={() => act(row, 'keep')}
                    >
                      {busy() === row.id ? '…' : 'Keep'}
                    </button>
                    <button
                      type="button"
                      class="poko-drop-restore-btn"
                      title="Restore previous price and pause auto-daily repricing for this listing"
                      disabled={Boolean(busy())}
                      onClick={() => act(row, 'restore')}
                    >
                      {busy() === row.id ? '…' : 'Restore old'}
                    </button>
                  </span>
                </Show>
              </li>
            );
          }}
        </For>
      </ul>
      <Show when={hiddenCount() > 0}>
        <button type="button" class="poko-sync-more" onClick={() => setShowAll((value) => !value)}>
          {showAll() ? 'Show less' : `Show ${hiddenCount()} more`}
        </button>
      </Show>
    </div>
  );
}
