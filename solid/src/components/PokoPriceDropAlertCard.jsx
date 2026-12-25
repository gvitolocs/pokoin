import { createEffect, createMemo, createSignal, For, onSettled, Show } from 'solid-js';
import { fetchPriceDropAlerts, submitPriceDropAlerts } from '@market/api.js';
import { formatFiatFromPkn, formatPkn } from '@market/pkn.js';
import { POKO_FULL_NAME } from '@market/poko-chat.js';
import { fetchCardPriceHistory, priceHistoryRange } from '@market/price-history.js';
import {
  buildDropChartStats,
  buildSparklineGeometry,
  resolvePokoDropOpinion,
} from '@market/price-drop-insights.js';
import mascotUrl from '@market/assets/pokoin-mascot@8x.png';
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
    condition: String(row?.condition || 'NM'),
    language: String(row?.language || 'EN'),
    cardImageUrl: String(row?.cardImageUrl || row?.imageUrl || ''),
    oldPricePkn: Number(row?.oldPricePkn ?? row?.old_price_pkn ?? 0) || 0,
    newPricePkn: Number(row?.newPricePkn ?? row?.new_price_pkn ?? 0) || 0,
    dropPct: Number(row?.dropPct ?? row?.drop_pct ?? 0) || 0,
    insights: row?.insights && typeof row.insights === 'object' ? row.insights : {},
    status: statusOf(row),
  };
}

function formatPrice(pkn, currency) {
  if (!Number.isFinite(pkn) || pkn <= 0) return '—';
  const cur = currency || 'EUR';
  return formatFiatFromPkn(pkn, cur) || formatPkn(pkn) || `${pkn} PKN`;
}

function cardDeskHref(row) {
  if (!row?.cardId) return '';
  const game = String(row.game || 'pokemon').trim();
  return !game || game === 'pokemon'
    ? `/marketplace/en/cards/${row.cardId}`
    : `/${game}/marketplace/en/cards/${row.cardId}`;
}

function shortDay(day) {
  if (!day || day.length < 10) return day || '';
  return `${day.slice(8, 10)}/${day.slice(5, 7)}`;
}

function UndoIcon() {
  return (
    <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true">
      <path
        d="M5.5 3.5L2.5 6.5l3 3M3 6.5h6.25a3.75 3.75 0 1 1 0 7.5H7"
        fill="none"
        stroke="currentColor"
        stroke-width="1.8"
        stroke-linecap="round"
        stroke-linejoin="round"
      />
    </svg>
  );
}

function CheckIcon() {
  return (
    <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true">
      <path
        d="M3.2 8.4l3.1 3.1 6.5-6.7"
        fill="none"
        stroke="currentColor"
        stroke-width="1.9"
        stroke-linecap="round"
        stroke-linejoin="round"
      />
    </svg>
  );
}

function ChartIcon() {
  return (
    <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true">
      <path
        d="M2.2 11.8l3.3-3.6 2.8 2.1 5.5-6.1"
        fill="none"
        stroke="currentColor"
        stroke-width="1.7"
        stroke-linecap="round"
        stroke-linejoin="round"
      />
    </svg>
  );
}

function DropMiniChart(props) {
  const [range, setRange] = createSignal('3m');
  const [hoverIdx, setHoverIdx] = createSignal(-1);
  const daysNum = () => (range() === '1m' ? 30 : 90);
  const stats = createMemo(() => buildDropChartStats(props.history, {
    condition: props.row.condition,
    language: props.row.language,
    days: daysNum(),
    newPricePkn: props.row.newPricePkn,
  }));
  const geom = createMemo(() => {
    const s = stats();
    if (!s) return null;
    return buildSparklineGeometry(s.days, {
      width: 280,
      height: 86,
      oldPricePkn: props.row.oldPricePkn,
      newPricePkn: props.row.newPricePkn,
    });
  });

  createEffect(stats, (s) => {
    props.onStats?.(s);
  });

  const activePoint = () => {
    const g = geom();
    if (!g || hoverIdx() < 0 || hoverIdx() >= g.points.length) return null;
    return g.points[hoverIdx()];
  };

  function onMove(event) {
    const g = geom();
    if (!g || !g.points.length) return;
    const rect = event.currentTarget.getBoundingClientRect();
    if (!rect.width) return;
    const x = ((event.clientX - rect.left) / rect.width) * g.width;
    let best = 0;
    let dist = Infinity;
    for (let i = 0; i < g.points.length; i += 1) {
      const d = Math.abs(g.points[i].x - x);
      if (d < dist) {
        dist = d;
        best = i;
      }
    }
    setHoverIdx(best);
  }

  return (
    <div class="poko-drop-chart-box">
      <div class="poko-drop-chart-head">
        <span class="poko-drop-chart-title">
          <ChartIcon />
          <Show
            when={activePoint()}
            fallback={<span>{stats()?.label || 'Price history'}</span>}
          >
            {(pt) => (
              <span class="poko-drop-chart-scrub">
                {shortDay(pt().day)} · <strong>{formatPrice(pt().pkn, props.currency)}</strong>
              </span>
            )}
          </Show>
        </span>
        <div class="poko-drop-range" role="group" aria-label="Chart range">
          <button
            type="button"
            class={['poko-drop-range-btn', { on: range() === '1m' }]}
            onClick={() => { setRange('1m'); setHoverIdx(-1); }}
          >
            1M
          </button>
          <button
            type="button"
            class={['poko-drop-range-btn', { on: range() === '3m' }]}
            onClick={() => { setRange('3m'); setHoverIdx(-1); }}
          >
            3M
          </button>
        </div>
      </div>

      <Show
        when={!props.loading}
        fallback={<div class="poko-drop-chart-skel" aria-hidden="true" />}
      >
        <Show
          when={geom()}
          fallback={<p class="poko-drop-chart-empty">No recent price history for this exact slice yet.</p>}
        >
          {(g) => {
            const gradId = `poko-drop-grad-${props.row.id.replace(/[^a-zA-Z0-9_-]/g, '')}`;
            return (
              <div class="poko-drop-svg-wrap">
                <svg
                  class="poko-drop-svg"
                  viewBox={`0 0 ${g().width} ${g().height}`}
                  preserveAspectRatio="none"
                  onPointerMove={onMove}
                  onPointerLeave={() => setHoverIdx(-1)}
                >
                  <defs>
                    <linearGradient id={gradId} x1="0" y1="0" x2="0" y2="1">
                      <stop offset="0%" stop-color={stats()?.color || '#ffe270'} stop-opacity="0.30" />
                      <stop offset="100%" stop-color={stats()?.color || '#ffe270'} stop-opacity="0.02" />
                    </linearGradient>
                  </defs>
                  <Show when={g().areaPath}>
                    <path d={g().areaPath} fill={`url(#${gradId})`} />
                  </Show>
                  <Show when={g().oldY != null}>
                    <line
                      x1={g().padX}
                      x2={g().width - g().padX}
                      y1={g().oldY}
                      y2={g().oldY}
                      class="poko-drop-ref is-old"
                    />
                  </Show>
                  <Show when={g().newY != null}>
                    <line
                      x1={g().padX}
                      x2={g().width - g().padX}
                      y1={g().newY}
                      y2={g().newY}
                      class="poko-drop-ref is-new"
                    />
                  </Show>
                  <path
                    d={g().linePath}
                    fill="none"
                    stroke={stats()?.color || '#ffe270'}
                    stroke-width="2"
                    stroke-linecap="round"
                    stroke-linejoin="round"
                  />
                  <Show when={activePoint()}>
                    {(pt) => (
                      <g>
                        <line
                          x1={pt().x}
                          x2={pt().x}
                          y1="4"
                          y2={g().bottomY}
                          class="poko-drop-scrub-line"
                        />
                        <circle
                          cx={pt().x}
                          cy={pt().y}
                          r="3.4"
                          fill="#14121d"
                          stroke={stats()?.color || '#ffe270'}
                          stroke-width="2"
                        />
                      </g>
                    )}
                  </Show>
                </svg>
                <div class="poko-drop-chart-legend">
                  <span class="is-old">Old {formatPrice(props.row.oldPricePkn, props.currency)}</span>
                  <span class="is-new">New {formatPrice(props.row.newPricePkn, props.currency)}</span>
                  <Show when={stats()?.trendPct != null}>
                    <span class={stats().trendPct < 0 ? 'is-down' : 'is-up'}>
                      {range().toUpperCase()} {stats().trendPct > 0 ? '+' : ''}{stats().trendPct.toFixed(1)}%
                    </span>
                  </Show>
                </div>
              </div>
            );
          }}
        </Show>
      </Show>
    </div>
  );
}

function DropAlertRow(props) {
  const row = () => props.row;
  const [history, setHistory] = createSignal(null);
  const [historyLoading, setHistoryLoading] = createSignal(false);
  const [historyLoaded, setHistoryLoaded] = createSignal(false);
  const [chartStats, setChartStats] = createSignal(null);

  const opinion = createMemo(() => resolvePokoDropOpinion(row(), chartStats()));
  const meta = () => [row().setName, row().condition, row().language, row().groupName].filter(Boolean).join(' · ');
  const pctText = () => `-${Number(row().dropPct || 0).toFixed(1)}%`;
  const recommendRestore = () => opinion().recommendedAction === 'restore';
  const deskHref = () => cardDeskHref(row());

  createEffect(
    () => props.expanded && !historyLoaded() && row().cardId,
    (shouldLoad) => {
      if (!shouldLoad) return;
      setHistoryLoaded(true);
      setHistoryLoading(true);
      const { from, to } = priceHistoryRange('3m', new Date().toISOString().slice(0, 10));
      fetchCardPriceHistory(row().cardId, {
        from,
        to,
        cmCondition: row().condition,
        cmLanguage: row().language,
        pkCondition: row().condition,
        pkLanguage: row().language,
      })
        .then((data) => setHistory(data))
        .finally(() => setHistoryLoading(false));
    },
  );

  return (
    <li class={['poko-drop-item', { 'is-open': props.expanded, 'is-resolved': row().status !== PENDING }]}>
      <div class="poko-drop-row-top">
        <button
          type="button"
          class="poko-drop-row-trigger"
          aria-expanded={String(props.expanded)}
          onClick={() => props.onToggle()}
        >
          <Show when={row().cardImageUrl}>
            <img class="poko-sync-thumb" src={row().cardImageUrl} alt="" loading="lazy" />
          </Show>
          <span class="poko-sync-copy">
            <span class="poko-drop-title-line">
              <strong>{row().cardName || 'Listing'}</strong>
              <span class={['poko-drop-verdict-pill', `is-${opinion().tone}`]}>
                {opinion().badge}
              </span>
            </span>
            <em>{meta()}</em>
            <span class="poko-drop-prices">
              <span class="poko-drop-old">{formatPrice(row().oldPricePkn, props.currency)}</span>
              <span class="poko-drop-arrow" aria-hidden="true">→</span>
              <strong class="poko-drop-new">{formatPrice(row().newPricePkn, props.currency)}</strong>
              <span class="poko-drop-pct">{pctText()}</span>
            </span>
          </span>
          <span class={['poko-drop-chev', { 'is-open': props.expanded }]} aria-hidden="true">
            <svg viewBox="0 0 16 16" width="13" height="13">
              <path d="M4.2 6.2L8 10l3.8-3.8" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" />
            </svg>
          </span>
        </button>

        <div class="poko-drop-row-btns">
          <Show
            when={row().status === PENDING}
            fallback={(
              <span class="poko-sync-actions is-decided">
                <span
                  class="poko-sync-pill is-done poko-drop-done-pill"
                  title={row().status === RESTORED ? 'Old price restored and removed from auto-daily group' : undefined}
                >
                  <CheckIcon /> {row().status === RESTORED ? 'Restored' : 'Kept'}
                </span>
                <Show when={row().status === KEPT}>
                  <button
                    type="button"
                    class="poko-sync-change"
                    disabled={Boolean(props.busy)}
                    onClick={() => props.onAct(row(), 'restore')}
                  >
                    Restore
                  </button>
                </Show>
              </span>
            )}
          >
            <button
              type="button"
              class={['poko-lit-btn', recommendRestore() ? 'is-gold' : 'is-glass']}
              title="Restore previous price and pause auto-daily repricing for this listing"
              disabled={Boolean(props.busy)}
              onClick={() => props.onAct(row(), 'restore')}
            >
              <UndoIcon />
              <span>{props.busy === row().id ? 'Restoring…' : 'Restore old'}</span>
            </button>
            <button
              type="button"
              class={['poko-lit-btn', !recommendRestore() ? 'is-mint' : 'is-glass']}
              disabled={Boolean(props.busy)}
              onClick={() => props.onAct(row(), 'keep')}
            >
              <CheckIcon />
              <span>{props.busy === row().id ? 'Saving…' : 'Keep'}</span>
            </button>
          </Show>
        </div>
      </div>

      <div class={['poko-drop-drawer', { 'is-open': props.expanded }]}>
        <div class="poko-drop-drawer-inner">
          <div class={['poko-drop-take', `is-${opinion().tone}`]}>
            <span class="poko-drop-take-avatar" aria-hidden="true">
              <img src={mascotUrl} alt="" />
            </span>
            <div class="poko-drop-take-body">
              <div class="poko-drop-take-head">
                <strong>{POKO_FULL_NAME}’s take</strong>
                <span class={['poko-drop-verdict-pill', `is-${opinion().tone}`]}>{opinion().badge}</span>
              </div>
              <p>{opinion().opinion}</p>
            </div>
          </div>

          <Show when={props.expanded}>
            <DropMiniChart
              row={row()}
              history={history()}
              loading={historyLoading()}
              currency={props.currency}
              onStats={setChartStats}
            />
          </Show>

          <div class="poko-drop-metrics">
            <Show when={opinion().soldMedianPkn}>
              <div class="poko-drop-metric">
                <span>Recent sales</span>
                <strong>{formatPrice(opinion().soldMedianPkn, props.currency)}</strong>
                <Show when={opinion().vsSoldPct != null}>
                  <em class={opinion().vsSoldPct <= -10 ? 'is-warn' : ''}>
                    new {opinion().vsSoldPct > 0 ? '+' : ''}{opinion().vsSoldPct.toFixed(0)}%
                  </em>
                </Show>
              </div>
            </Show>
            <Show when={opinion().marketFloorPkn}>
              <div class="poko-drop-metric">
                <span>Market floor</span>
                <strong>{formatPrice(opinion().marketFloorPkn, props.currency)}</strong>
                <Show when={opinion().vsMarketFloorPct != null}>
                  <em class={opinion().vsMarketFloorPct <= -10 ? 'is-warn' : ''}>
                    new {opinion().vsMarketFloorPct > 0 ? '+' : ''}{opinion().vsMarketFloorPct.toFixed(0)}%
                  </em>
                </Show>
              </div>
            </Show>
            <Show when={chartStats()}>
              {(s) => (
                <div class="poko-drop-metric">
                  <span>Window range</span>
                  <strong>{formatPrice(s().lowPkn, props.currency)} – {formatPrice(s().highPkn, props.currency)}</strong>
                  <Show when={s().vsLowPct != null && s().vsLowPct < 0}>
                    <em class="is-warn">{Math.abs(s().vsLowPct).toFixed(0)}% under floor</em>
                  </Show>
                </div>
              )}
            </Show>
            <Show when={opinion().activeOffers != null}>
              <div class="poko-drop-metric">
                <span>Active offers</span>
                <strong>{opinion().activeOffers} {opinion().activeOffers === 1 ? 'listing' : 'listings'}</strong>
                <em class={opinion().activeOffers <= 2 ? 'is-warn' : ''}>
                  {opinion().activeOffers <= 2 ? 'Thin book' : 'Active book'}
                </em>
              </div>
            </Show>
          </div>

          <div class="poko-drop-foot">
            <Show when={deskHref()}>
              <a class="poko-drop-link" href={deskHref()} target="_blank" rel="noopener noreferrer">
                Open card desk ↗
              </a>
            </Show>
            <Show when={props.onAskPoko}>
              <button
                type="button"
                class="poko-lit-btn is-glass is-xs"
                onClick={() => props.onAskPoko(row(), opinion())}
              >
                Ask {POKO_FULL_NAME} deeper
              </button>
            </Show>
          </div>
        </div>
      </div>
    </li>
  );
}

/**
 * Interactive >=10% daily price-drop alert inside a Poko chat bubble.
 * Features tactile Poko-style buttons, expandable per-card price history graph,
 * cross-market insights, and Poko's downball assessment.
 */
export default function PokoPriceDropAlertCard(props) {
  const batchId = () => String(props.event?.metadata?.batchId || props.event?.turnId || props.event?.id || '');
  const initialItems = (props.event?.metadata?.items || []).map(normalizeAlert).filter((row) => row.id);
  const [items, setItems] = createSignal(initialItems);
  const [busy, setBusy] = createSignal('');
  const [error, setError] = createSignal('');
  const [showAll, setShowAll] = createSignal(false);
  // Auto-open the first card when the alert has 1–2 items so the chart & Poko's take shine immediately.
  const [openId, setOpenId] = createSignal(initialItems.length > 0 && initialItems.length <= 2 ? initialItems[0].id : '');

  const pendingItems = () => items().filter((row) => row.status === PENDING);
  const visibleItems = () => (showAll() ? items() : items().slice(0, PREVIEW_LIMIT));
  const hiddenCount = () => Math.max(0, items().length - PREVIEW_LIMIT);
  const currency = () => buyerCurrency() || 'EUR';
  const downballedCount = () => pendingItems().filter((row) => row.insights?.verdict === 'likely_downballed').length;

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
        const byId = new Map(live.map((row) => [row.id, row]));
        const preview = items().map((row) => {
          const fresh = byId.get(row.id);
          return fresh ? { ...row, status: fresh.status, insights: Object.keys(fresh.insights || {}).length ? fresh.insights : row.insights } : row;
        });
        const seen = new Set(preview.map((row) => row.id));
        const rest = live.filter((row) => !seen.has(row.id));
        const merged = [...preview, ...rest];
        setItems(merged);
        if (!openId() && merged.length > 0 && merged.length <= 2) {
          setOpenId(merged[0].id);
        }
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
        <span class="poko-drop-head-title">
          <strong>Price drop alert (≥10%)</strong>
          <Show when={downballedCount() > 0}>
            <span class="poko-drop-verdict-pill is-danger">{downballedCount()} downballed</span>
          </Show>
        </span>
        <Show
          when={pendingItems().length}
          fallback={<span class="poko-sync-pill is-done"><CheckIcon /> All reviewed</span>}
        >
          <span class="poko-sync-pill is-drop">{pendingItems().length} to review</span>
        </Show>
      </div>
      <Show when={pendingItems().length >= 2}>
        <div class="poko-drop-bulk">
          <button
            type="button"
            class={['poko-lit-btn', downballedCount() > 0 ? 'is-gold' : 'is-glass']}
            disabled={Boolean(busy())}
            onClick={() => actAll('restore')}
          >
            <UndoIcon />
            <span>{busy() === 'all' ? 'Working…' : 'Restore all old'}</span>
          </button>
          <button
            type="button"
            class={['poko-lit-btn', downballedCount() === 0 ? 'is-mint' : 'is-glass']}
            disabled={Boolean(busy())}
            onClick={() => actAll('keep')}
          >
            <CheckIcon />
            <span>{busy() === 'all' ? 'Working…' : 'Keep all new'}</span>
          </button>
        </div>
      </Show>
      <Show when={error()}><p class="poko-sync-error" role="alert">{error()}</p></Show>
      <ul class="poko-drop-list">
        <For each={visibleItems()}>
          {(row) => (
            <DropAlertRow
              row={row}
              currency={currency()}
              busy={busy()}
              expanded={openId() === row.id}
              onToggle={() => setOpenId((cur) => (cur === row.id ? '' : row.id))}
              onAct={act}
              onAskPoko={props.onAskPoko}
            />
          )}
        </For>
      </ul>
      <Show when={hiddenCount() > 0}>
        <button type="button" class="poko-lit-btn is-glass is-xs poko-sync-more" onClick={() => setShowAll((value) => !value)}>
          {showAll() ? 'Show less' : `Show ${hiddenCount()} more`}
        </button>
      </Show>
    </div>
  );
}
