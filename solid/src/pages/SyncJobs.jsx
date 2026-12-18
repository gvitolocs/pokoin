import { createEffect, createMemo, createSignal, For, Show } from 'solid-js';
import { useSearchParams } from '@solidjs/router';
import {
  fetchCardTraderStatus,
  fetchCardTraderSyncStatus,
  fetchPowerToolsStatus,
  fetchPricingGroups,
  syncCardTraderInventory,
} from '@market/api.js';
import {
  clearSellerJobs,
  readSellerJobs,
  recordSellerJob,
} from '@market/seller-power-tools.js';
import '@market/power-tools.css';
import { Alert, EmptyDesk } from '../components/Desk.jsx';
import { PtTableSkeleton } from '../components/PtSkeleton.jsx';
import SignedIn from '../components/SignedIn.jsx';
import StockNav from '../components/StockNav.jsx';
import { authUid, getBearer } from '../stores/auth.js';
import { allowMypokoinPreview, MYPOKOIN_PREVIEW_BANNER } from './mypokoin-preview.js';

const LEDGER_TABS = [
  { id: 'all', label: 'All Events' },
  { id: 'quantity', label: 'Quantity Sync' },
  { id: 'price', label: 'Price Sync' },
  { id: 'reservation', label: 'Reservations & Orders' },
  { id: 'sync', label: 'Channel Sync' },
];

const PREVIEW_JOBS = [
  {
    id: 'prev-j1',
    kind: 'sync',
    title: 'CardTrader Inventory Sync',
    channel: 'CardTrader',
    status: 'ok',
    total: 1533,
    succeeded: 1533,
    failed: 0,
    durationMs: 4210,
    createdAt: '2026-12-16T01:45:00Z',
    summary: 'Synced 1,533 listings · 0 mismatches',
    errors: [],
  },
  {
    id: 'prev-j2',
    kind: 'price',
    title: 'Rarity Floor Enforcement (clamp)',
    channel: 'Pokoin + CardTrader',
    status: 'partial',
    total: 42,
    succeeded: 40,
    failed: 2,
    durationMs: 2890,
    createdAt: '2026-12-16T01:12:00Z',
    summary: 'Clamped 40/42 under-floor listings',
    errors: ['Charizard GX: rate limited by upstream', 'Pikachu Promo: listing already sold'],
  },
  {
    id: 'prev-j3',
    kind: 'quantity',
    title: 'By-Expansion Bulk · Pokémon Card 151',
    channel: 'Pokoin',
    status: 'ok',
    total: 24,
    succeeded: 24,
    failed: 0,
    durationMs: 1840,
    createdAt: '2026-12-15T22:18:00Z',
    summary: 'Listed 24/24 rows (39 cards)',
    errors: [],
  },
];

function SyncJobsDesk(props) {
  const uid = () => String(authUid() || '');
  const [ctStatus, setCtStatus] = createSignal(null);
  const [syncStatus, setSyncStatus] = createSignal(null);
  const [ptStatus, setPtStatus] = createSignal(null);
  const [groups, setGroups] = createSignal([]);
  const [jobs, setJobs] = createSignal(readSellerJobs());
  const [tab, setTab] = createSignal('all');
  const [onlyFailed, setOnlyFailed] = createSignal(false);
  const [expandedId, setExpandedId] = createSignal('');
  const [loading, setLoading] = createSignal(!props.preview);
  const [syncing, setSyncing] = createSignal(false);
  const [error, setError] = createSignal('');
  const [notice, setNotice] = createSignal('');

  async function refreshLive() {
    if (props.preview) {
      setCtStatus({ connected: true, username: 'CardRails_EU' });
      setSyncStatus({ lastSyncAt: '2026-12-16T01:45:00Z', imported: 1533, mismatches: 0, status: 'ok' });
      setPtStatus({ connected: true });
      setGroups([
        { id: 'g1', name: 'Base Set Holos', autoDaily: true, lastAppliedAt: '2026-12-16T00:15:00Z', count: 48 },
        { id: 'g2', name: 'Modern SIR / IR', autoDaily: true, lastAppliedAt: '2026-12-16T00:16:00Z', count: 112 },
      ]);
      if (!readSellerJobs().length) setJobs(PREVIEW_JOBS);
      setLoading(false);
      return;
    }
    const id = uid();
    if (!id) return;
    setLoading(true);
    try {
      const token = await getBearer();
      const [ct, sync, pt, pg] = await Promise.all([
        fetchCardTraderStatus(token).catch(() => null),
        fetchCardTraderSyncStatus(token).catch(() => null),
        fetchPowerToolsStatus(token).catch(() => null),
        fetchPricingGroups(token).catch(() => null),
      ]);
      setCtStatus(ct);
      setSyncStatus(sync);
      setPtStatus(pt);
      setGroups(Array.isArray(pg?.groups) ? pg.groups : []);
      setJobs(readSellerJobs());
    } catch (err) {
      setError(err.message || 'Could not load sync & job telemetry.');
    } finally {
      setLoading(false);
    }
  }

  createEffect(
    () => (props.preview ? 'preview' : uid()),
    () => { void refreshLive(); },
  );

  async function triggerCtSync() {
    if (syncing()) return;
    setError('');
    setNotice('');
    if (props.preview) {
      setNotice('Preview mode: triggered CardTrader inventory sync.');
      return;
    }
    const startedAt = Date.now();
    setSyncing(true);
    try {
      const token = await getBearer();
      const res = await syncCardTraderInventory(token, { force: true });
      const total = Number(res?.synced ?? res?.imported ?? res?.total ?? 0) || 0;
      const failed = Number(res?.failed ?? 0) || 0;
      recordSellerJob({
        kind: 'sync',
        title: 'CardTrader Inventory Sync',
        channel: 'CardTrader',
        total,
        succeeded: Math.max(0, total - failed),
        failed,
        durationMs: Date.now() - startedAt,
        summary: res?.message || `Synced ${total} CardTrader products`,
      });
      setNotice(res?.message || 'CardTrader inventory sync completed.');
      await refreshLive();
    } catch (err) {
      recordSellerJob({
        kind: 'sync',
        title: 'CardTrader Inventory Sync',
        channel: 'CardTrader',
        status: 'failed',
        total: 1,
        succeeded: 0,
        failed: 1,
        durationMs: Date.now() - startedAt,
        summary: err.message || 'Sync failed',
        errors: [err.message || 'Unknown error'],
      });
      setJobs(readSellerJobs());
      setError(err.message || 'CardTrader sync failed.');
    } finally {
      setSyncing(false);
    }
  }

  const filteredJobs = createMemo(() => {
    const kind = tab();
    const failOnly = onlyFailed();
    return jobs().filter((j) => {
      if (kind !== 'all' && j.kind !== kind) return false;
      if (failOnly && !(j.failed > 0 || j.status === 'failed' || j.status === 'partial')) return false;
      return true;
    });
  });

  const failedTotal = createMemo(() => jobs().filter((j) => j.failed > 0 || j.status === 'failed' || j.status === 'partial').length);
  const autoGroups = createMemo(() => groups().filter((g) => g.autoDaily));

  return (
    <div class="page desk pt-page">
      <Show when={props.preview}>
        <p class="scan-preview-banner" role="status">{MYPOKOIN_PREVIEW_BANNER}</p>
      </Show>
      <StockNav
        title="Sync & Jobs"
        lede="Live channel connections, scheduled Pricer Bot jobs, and Quantity / Price / Reservation sync ledger with failure diagnostics."
      >
        <button type="button" class="btn ghost" onClick={() => void refreshLive()}>Refresh</button>
        <button type="button" class="btn" disabled={syncing()} onClick={triggerCtSync}>
          {syncing() ? 'Syncing CardTrader…' : 'Sync CardTrader now'}
        </button>
      </StockNav>

      <Alert>{error()}</Alert>
      <Show when={notice()}>
        <div class="pt-note-ok" role="status">{notice()}</div>
      </Show>

      <div class="pt-summary">
        <div class={['pt-stat', loading() ? '' : (ctStatus()?.connected ? 'is-ok' : 'is-warn')]}>
          <strong>
            <Show when={!loading()} fallback={<span class="pt-skel pt-skel-val" aria-hidden="true" />}>
              {ctStatus()?.connected ? 'Connected' : 'Not linked'}
            </Show>
          </strong>
          <span>CardTrader Bridge</span>
          <small>
            <Show when={!loading()} fallback={<span class="pt-skel pt-skel-sub" aria-hidden="true" />}>
              {syncStatus()?.lastSyncAt
                ? `Last sync ${String(syncStatus().lastSyncAt).replace('T', ' ').slice(0, 16)}`
                : 'No sync recorded yet'}
            </Show>
          </small>
        </div>
        <div class={['pt-stat', ptStatus()?.connected ? 'is-ok' : '']}>
          <strong>{ptStatus()?.connected ? 'Connected' : 'Standby'}</strong>
          <span>Power Tools Sync</span>
          <small><a href="/inventory/sync-review" style={{ color: 'var(--yellow)' }}>Open mismatch review →</a></small>
        </div>
        <div class="pt-stat is-gold">
          <strong>{autoGroups().length}</strong>
          <span>Auto-Daily Pricer Bots</span>
          <small>{groups().length} total pricing groups</small>
        </div>
        <div class={['pt-stat', failedTotal() > 0 ? 'is-bad' : 'is-ok']}>
          <strong>{failedTotal()}</strong>
          <span>Jobs with warnings / errors</span>
          <small>{jobs().length} logged operations</small>
        </div>
      </div>

      <section class="pt-card">
        <div class="pt-card-head">
          <div>
            <h2>Scheduled Pricer Bot Jobs</h2>
            <p>Pricing groups configured to reprice automatically on schedule.</p>
          </div>
          <a class="btn ghost" href="/mypokoin/pricer">Manage Pricer</a>
        </div>
        <Show
          when={!loading() && groups().length > 0}
          fallback={(
            <Show when={!loading()} fallback={<PtTableSkeleton cols={3} rows={3} label="Loading pricing groups" />}>
              <EmptyDesk nested title="No pricing groups yet" lede="Create a pricing group in Pricer to schedule automatic daily repricing." />
            </Show>
          )}
        >
          <div class="pt-table-wrap">
            <table class="pt-table">
              <thead>
                <tr>
                  <th>Group</th>
                  <th>Schedule</th>
                  <th>Last Run</th>
                </tr>
              </thead>
              <tbody>
                <For each={groups()}>
                  {(g) => (
                    <tr>
                      <td class="pt-card-title">{g.name || g.id}</td>
                      <td>
                        <span class={['pt-pill', g.autoDaily ? 'is-ok' : '']}>
                          {g.autoDaily ? 'Auto-daily active' : 'Manual only'}
                        </span>
                      </td>
                      <td class="pt-mono">{g.lastAppliedAt ? String(g.lastAppliedAt).replace('T', ' ').slice(0, 16) : 'Never run'}</td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </div>
        </Show>
      </section>

      <section class="pt-card">
        <div class="pt-card-head">
          <div class="pt-tabs">
            <For each={LEDGER_TABS}>
              {(t) => (
                <button type="button" class={['pt-tab', { on: tab() === t.id }]} onClick={() => setTab(t.id)}>
                  {t.label}
                </button>
              )}
            </For>
          </div>
          <div class="pt-controls">
            <label class="pt-check-row">
              <input type="checkbox" checked={onlyFailed()} onChange={(e) => setOnlyFailed(e.currentTarget.checked)} />
              <span>Only failed ({failedTotal()})</span>
            </label>
            <Show when={jobs().length > 0}>
              <button
                type="button"
                class="btn ghost"
                onClick={() => { clearSellerJobs(); setJobs([]); }}
              >
                Clear log
              </button>
            </Show>
          </div>
        </div>

        <Show
          when={filteredJobs().length > 0}
          fallback={
            <EmptyDesk
              title={onlyFailed() ? 'Zero failed jobs' : 'No sync or bulk jobs logged yet'}
              lede="Every CardTrader sync, By-Expansion Bulk, Bulk Edit, Floor Enforcement, and Relist run logs its telemetry here."
            />
          }
        >
          <div class="pt-table-wrap">
            <table class="pt-table">
              <thead>
                <tr>
                  <th>Timestamp</th>
                  <th>Operation</th>
                  <th>Channel</th>
                  <th>Result</th>
                  <th>Duration</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                <For each={filteredJobs()}>
                  {(job) => (
                    <>
                      <tr>
                        <td class="pt-mono">{String(job.createdAt || '').replace('T', ' ').slice(0, 16)}</td>
                        <td>
                          <div class="pt-card-title">{job.title}</div>
                          <div class="pt-card-sub">{job.summary}</div>
                        </td>
                        <td><span class="pt-pill">{job.channel}</span></td>
                        <td>
                          <span class={['pt-pill', job.status === 'ok' ? 'is-ok' : (job.status === 'partial' ? 'is-warn' : 'is-bad')]}>
                            {job.succeeded}/{job.total} ok{job.failed > 0 ? ` · ${job.failed} err` : ''}
                          </span>
                        </td>
                        <td class="pt-mono">{job.durationMs ? `${(job.durationMs / 1000).toFixed(1)}s` : '—'}</td>
                        <td>
                          <Show when={job.errors?.length}>
                            <button
                              type="button"
                              class="btn ghost"
                              onClick={() => setExpandedId(expandedId() === job.id ? '' : job.id)}
                            >
                              {expandedId() === job.id ? 'Hide errors' : `Errors (${job.errors.length})`}
                            </button>
                          </Show>
                        </td>
                      </tr>
                      <Show when={expandedId() === job.id && job.errors?.length}>
                        <tr>
                          <td colspan="6" style={{ background: 'rgb(255 107 107 / 0.06)' }}>
                            <ul style={{ margin: '4px 0', 'padding-left': '18px', color: '#ffb4b4', 'font-size': '12.5px' }}>
                              <For each={job.errors}>{(line) => <li>{line}</li>}</For>
                            </ul>
                          </td>
                        </tr>
                      </Show>
                    </>
                  )}
                </For>
              </tbody>
            </table>
          </div>
        </Show>
      </section>
    </div>
  );
}

export default function SyncJobs() {
  const [params] = useSearchParams();
  const preview = () => allowMypokoinPreview(params);
  return (
    <Show when={preview()} fallback={<SignedIn early from="/mypokoin/jobs"><SyncJobsDesk /></SignedIn>}>
      <SyncJobsDesk preview />
    </Show>
  );
}
