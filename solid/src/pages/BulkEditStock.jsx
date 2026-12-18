import { createEffect, createMemo, createSignal, For, Show } from 'solid-js';
import { useSearchParams } from '@solidjs/router';
import {
  cancelListing,
  fetchAllSellerListings,
  imageSrc,
  updateListing,
} from '@market/api.js';
import {
  filterInventoryRows,
  inventoryFacets,
  rowLocationText,
  sortInventoryRows,
} from '@market/inventory-listings.js';
import {
  planBulkStockEdits,
  recordSellerJob,
} from '@market/seller-power-tools.js';
import '@market/power-tools.css';
import { Alert, EmptyDesk } from '../components/Desk.jsx';
import { PtTableSkeleton } from '../components/PtSkeleton.jsx';
import LocationFilter from '../components/inventory/LocationFilter.jsx';
import SignedIn from '../components/SignedIn.jsx';
import StockNav from '../components/StockNav.jsx';
import { authUid, getBearer } from '../stores/auth.js';
import { allowMypokoinPreview, MYPOKOIN_PREVIEW_BANNER, previewListings } from './mypokoin-preview.js';

const CONDITIONS = ['NM', 'SP', 'MP', 'PL', 'PO'];
const LANGUAGES = ['EN', 'IT', 'JP', 'DE', 'FR', 'ES', 'PT', 'KO', 'ZH'];

function BulkEditStockDesk(props) {
  const uid = () => String(authUid() || '');
  const [rows, setRows] = createSignal([]);
  const [loading, setLoading] = createSignal(true);
  const [query, setQuery] = createSignal('');
  const [locationFilter, setLocationFilter] = createSignal('');
  const [statusFilter, setStatusFilter] = createSignal('');
  const [condFilter, setCondFilter] = createSignal('');
  const [langFilter, setLangFilter] = createSignal('');
  const [selected, setSelected] = createSignal(new Set());

  // Bulk patch fields
  const [priceMode, setPriceMode] = createSignal('keep');
  const [priceValue, setPriceValue] = createSignal('');
  const [priceFloorPkn, setPriceFloorPkn] = createSignal(1);
  const [condition, setCondition] = createSignal('keep');
  const [language, setLanguage] = createSignal('keep');
  const [locationMode, setLocationMode] = createSignal('keep');
  const [locationBox, setLocationBox] = createSignal('');
  const [sequentialSlots, setSequentialSlots] = createSignal(false);
  const [stackSize, setStackSize] = createSignal(50);
  const [startStack, setStartStack] = createSignal(1);
  const [statusPatch, setStatusPatch] = createSignal('keep');
  const [qtyMode, setQtyMode] = createSignal('keep');
  const [qtyValue, setQtyValue] = createSignal(1);
  const [commentMode, setCommentMode] = createSignal('keep');
  const [commentText, setCommentText] = createSignal('');

  const [busy, setBusy] = createSignal(false);
  const [progress, setProgress] = createSignal({ done: 0, total: 0 });
  const [error, setError] = createSignal('');
  const [notice, setNotice] = createSignal('');
  const [confirmUnlist, setConfirmUnlist] = createSignal(false);

  createEffect(
    () => (props.preview ? 'preview' : uid()),
    (id) => {
      if (id === 'preview') {
        const list = previewListings();
        setRows(list);
        setSelected(new Set(list.slice(0, 3).map((r) => String(r.id))));
        setLoading(false);
        return undefined;
      }
      if (!id) return undefined;
      let cancelled = false;
      setLoading(true);
      getBearer()
        .then((token) => fetchAllSellerListings(id, token))
        .then((list) => {
          if (!cancelled) setRows(Array.isArray(list) ? list : []);
        })
        .catch((err) => {
          if (!cancelled) setError(err.message || 'Could not load listings.');
        })
        .finally(() => {
          if (!cancelled) setLoading(false);
        });
      return () => { cancelled = true; };
    },
  );

  const facets = createMemo(() => inventoryFacets(rows()));
  const filtered = createMemo(() => sortInventoryRows(
    filterInventoryRows(rows(), {
      query: query(),
      location: locationFilter(),
      status: statusFilter(),
      condition: condFilter(),
      language: langFilter(),
    }),
    'newest',
  ));

  const selectedRows = createMemo(() => {
    const sel = selected();
    return rows().filter((r) => sel.has(String(r.id)));
  });

  const plannedEdits = createMemo(() => planBulkStockEdits(selectedRows(), {
    priceMode: priceMode(),
    priceValue: priceValue(),
    priceFloorPkn: priceFloorPkn(),
    condition: condition(),
    language: language(),
    locationMode: locationMode(),
    locationBox: locationBox(),
    sequentialSlots: sequentialSlots(),
    stackSize: stackSize(),
    startStack: startStack(),
    startPosition: 1,
    status: statusPatch(),
    qtyMode: qtyMode(),
    qtyValue: qtyValue(),
    commentMode: commentMode(),
    commentText: commentText(),
  }));

  const planById = createMemo(() => {
    const m = new Map();
    for (const p of plannedEdits()) m.set(p.id, p);
    return m;
  });

  function toggleOne(id) {
    const next = new Set(selected());
    if (next.has(id)) next.delete(id);
    else next.add(id);
    setSelected(next);
  }

  function selectAllFiltered() {
    setSelected(new Set(filtered().map((r) => String(r.id))));
  }

  function resetForm() {
    setPriceMode('keep');
    setPriceValue('');
    setCondition('keep');
    setLanguage('keep');
    setLocationMode('keep');
    setLocationBox('');
    setStatusPatch('keep');
    setQtyMode('keep');
    setCommentMode('keep');
    setCommentText('');
  }

  async function applyChanges() {
    const plans = plannedEdits();
    if (!plans.length || busy()) return;
    setError('');
    setNotice('');
    if (props.preview) {
      setNotice(`Preview mode: would update ${plans.length} listings in one pass.`);
      return;
    }
    const startedAt = Date.now();
    setBusy(true);
    setProgress({ done: 0, total: plans.length });
    const errors = [];
    let succeeded = 0;
    const updatedMap = new Map();

    try {
      const token = await getBearer();
      for (let i = 0; i < plans.length; i += 1) {
        const plan = plans[i];
        try {
          await updateListing(plan.id, plan.body, token);
          updatedMap.set(plan.id, plan.body);
          succeeded += 1;
        } catch (err) {
          errors.push(`${plan.row.cardName || plan.id}: ${err.message || 'failed'}`);
        }
        setProgress({ done: i + 1, total: plans.length });
      }
      if (updatedMap.size) {
        setRows((prev) => prev.map((r) => {
          const patch = updatedMap.get(String(r.id));
          return patch ? { ...r, ...patch } : r;
        }));
      }
      recordSellerJob({
        kind: priceMode() !== 'keep' ? 'price' : 'bulk',
        title: `Bulk Edit Stock (${plans.length} listings)`,
        channel: 'Pokoin + CardTrader',
        total: plans.length,
        succeeded,
        failed: errors.length,
        durationMs: Date.now() - startedAt,
        summary: `Updated ${succeeded}/${plans.length} listings`,
        errors,
      });
      if (succeeded) setNotice(`Updated ${succeeded} of ${plans.length} listings.`);
      if (errors.length) setError(`${errors.length} failed: ${errors.slice(0, 3).join(' · ')}`);
    } catch (err) {
      setError(err.message || 'Bulk edit failed.');
    } finally {
      setBusy(false);
    }
  }

  async function unlistSelected() {
    const targets = selectedRows();
    if (!targets.length || busy()) return;
    setConfirmUnlist(false);
    setError('');
    setNotice('');
    if (props.preview) {
      setNotice(`Preview mode: would unlist ${targets.length} listings.`);
      return;
    }
    const startedAt = Date.now();
    setBusy(true);
    setProgress({ done: 0, total: targets.length });
    const errors = [];
    let succeeded = 0;
    const removed = new Set();

    try {
      const token = await getBearer();
      for (let i = 0; i < targets.length; i += 1) {
        const row = targets[i];
        try {
          await cancelListing(row.id, token, uid());
          removed.add(String(row.id));
          succeeded += 1;
        } catch (err) {
          errors.push(`${row.cardName || row.id}: ${err.message || 'failed'}`);
        }
        setProgress({ done: i + 1, total: targets.length });
      }
      if (removed.size) {
        setRows((prev) => prev.filter((r) => !removed.has(String(r.id))));
        setSelected(new Set());
      }
      recordSellerJob({
        kind: 'quantity',
        title: `Bulk Unlist (${targets.length} listings)`,
        channel: 'Pokoin + CardTrader',
        total: targets.length,
        succeeded,
        failed: errors.length,
        durationMs: Date.now() - startedAt,
        summary: `Unlisted ${succeeded}/${targets.length} listings`,
        errors,
      });
      if (succeeded) setNotice(`Unlisted ${succeeded} listings.`);
      if (errors.length) setError(`${errors.length} failed: ${errors.slice(0, 3).join(' · ')}`);
    } catch (err) {
      setError(err.message || 'Bulk unlist failed.');
    } finally {
      setBusy(false);
    }
  }

  return (
    <div class="page desk pt-page">
      <Show when={props.preview}>
        <p class="scan-preview-banner" role="status">{MYPOKOIN_PREVIEW_BANNER}</p>
      </Show>
      <StockNav
        title="Bulk Edit Stock"
        lede="Filter and select live listings to adjust prices, condition, language, storage boxes, status, or unlist in one verified pass."
      >
        <a class="btn ghost" href="/mypokoin">Back to Listings</a>
      </StockNav>

      <Alert>{error()}</Alert>
      <Show when={notice()}>
        <div class="pt-note-ok" role="status">{notice()}</div>
      </Show>

      <div class="pt-summary">
        <div class="pt-stat">
          <strong>{rows().length.toLocaleString('en-US')}</strong>
          <span>Total listings</span>
        </div>
        <div class="pt-stat">
          <strong>{filtered().length.toLocaleString('en-US')}</strong>
          <span>Matching filter</span>
        </div>
        <div class="pt-stat is-gold">
          <strong>{selectedRows().length.toLocaleString('en-US')}</strong>
          <span>Selected</span>
        </div>
        <div class="pt-stat is-ok">
          <strong>{plannedEdits().length.toLocaleString('en-US')}</strong>
          <span>Pending changes</span>
        </div>
      </div>

      <section class="pt-card">
        <div class="pt-card-head">
          <div>
            <h2>1. Bulk Changes to Apply</h2>
            <p>Leave any field on “Keep” to leave it untouched. Live diff badges preview every change below before saving.</p>
          </div>
          <button type="button" class="btn ghost" onClick={resetForm}>Reset changes</button>
        </div>

        <div class="pt-controls">
          <div class="pt-field">
            <label for="be-price">Price</label>
            <select id="be-price" class="pt-select" value={priceMode()} onChange={(e) => setPriceMode(e.currentTarget.value)}>
              <option value="keep">Keep</option>
              <option value="pct">Adjust % (±)</option>
              <option value="delta">Adjust PKN (±)</option>
              <option value="flat">Set flat PKN</option>
            </select>
          </div>
          <Show when={priceMode() !== 'keep'}>
            <div class="pt-field">
              <label for="be-pval">{priceMode() === 'pct' ? 'Percent (e.g. -10)' : 'Amount (PKN)'}</label>
              <input id="be-pval" class="pt-input" type="number" value={priceValue()} onInput={(e) => setPriceValue(e.currentTarget.value)} />
            </div>
            <div class="pt-field">
              <label for="be-pfloor">Min floor PKN</label>
              <input id="be-pfloor" class="pt-input" type="number" min="1" value={priceFloorPkn()} onInput={(e) => setPriceFloorPkn(Number(e.currentTarget.value) || 1)} />
            </div>
          </Show>

          <div class="pt-field">
            <label for="be-cond">Condition</label>
            <select id="be-cond" class="pt-select" value={condition()} onChange={(e) => setCondition(e.currentTarget.value)}>
              <option value="keep">Keep</option>
              <For each={CONDITIONS}>{(c) => <option value={c}>{c}</option>}</For>
            </select>
          </div>

          <div class="pt-field">
            <label for="be-lang">Language</label>
            <select id="be-lang" class="pt-select" value={language()} onChange={(e) => setLanguage(e.currentTarget.value)}>
              <option value="keep">Keep</option>
              <For each={LANGUAGES}>{(l) => <option value={l}>{l}</option>}</For>
            </select>
          </div>

          <div class="pt-field">
            <label for="be-loc">Location</label>
            <select id="be-loc" class="pt-select" value={locationMode()} onChange={(e) => setLocationMode(e.currentTarget.value)}>
              <option value="keep">Keep</option>
              <option value="set">Move to box…</option>
              <option value="clear">No location</option>
            </select>
          </div>
          <Show when={locationMode() === 'set'}>
            <div class="pt-field">
              <label for="be-box">Target box</label>
              <input id="be-box" list="be-box-list" class="pt-input" placeholder="e.g. BOX-28" value={locationBox()} onInput={(e) => setLocationBox(e.currentTarget.value)} />
              <datalist id="be-box-list">
                <For each={facets().locations || []}>{(loc) => <option value={loc} />}</For>
              </datalist>
            </div>
            <div class="pt-field">
              <label for="be-st">Stack size</label>
              <input id="be-st" class="pt-input" type="number" min="1" value={stackSize()} onInput={(e) => setStackSize(Number(e.currentTarget.value) || 1)} />
            </div>
            <label class="pt-check-row" style={{ 'margin-bottom': '8px' }}>
              <input type="checkbox" checked={sequentialSlots()} onChange={(e) => setSequentialSlots(e.currentTarget.checked)} />
              <span>Sequential slots</span>
            </label>
          </Show>

          <div class="pt-field">
            <label for="be-qty">Quantity</label>
            <select id="be-qty" class="pt-select" value={qtyMode()} onChange={(e) => setQtyMode(e.currentTarget.value)}>
              <option value="keep">Keep</option>
              <option value="set">Set exact</option>
              <option value="delta">Add / subtract (±)</option>
            </select>
          </div>
          <Show when={qtyMode() !== 'keep'}>
            <div class="pt-field">
              <label for="be-qval">Qty value</label>
              <input id="be-qval" class="pt-input" type="number" value={qtyValue()} onInput={(e) => setQtyValue(Number(e.currentTarget.value) || 0)} />
            </div>
          </Show>

          <div class="pt-field">
            <label for="be-status">Status</label>
            <select id="be-status" class="pt-select" value={statusPatch()} onChange={(e) => setStatusPatch(e.currentTarget.value)}>
              <option value="keep">Keep</option>
              <option value="active">Live (Active)</option>
              <option value="paused">Paused</option>
            </select>
          </div>

          <div class="pt-field">
            <label for="be-note">Comment</label>
            <select id="be-note" class="pt-select" value={commentMode()} onChange={(e) => setCommentMode(e.currentTarget.value)}>
              <option value="keep">Keep</option>
              <option value="set">Set / clear note</option>
            </select>
          </div>
          <Show when={commentMode() === 'set'}>
            <div class="pt-field is-grow">
              <label for="be-ntxt">Note text (blank clears)</label>
              <input id="be-ntxt" class="pt-input" value={commentText()} onInput={(e) => setCommentText(e.currentTarget.value)} />
            </div>
          </Show>
        </div>
      </section>

      <section class="pt-card">
        <div class="pt-card-head">
          <div>
            <h2>2. Select Target Listings</h2>
            <p>Use box/stack filter or search to target exact inventory slices.</p>
          </div>
          <div class="pt-controls">
            <button type="button" class="btn ghost" onClick={selectAllFiltered}>Select all {filtered().length}</button>
            <button type="button" class="btn ghost" onClick={() => setSelected(new Set())}>Clear selection</button>
          </div>
        </div>

        <div class="inv-rail">
          <input
            class="inv-search"
            type="search"
            placeholder="Search name, set, collector…"
            value={query()}
            onInput={(e) => setQuery(e.currentTarget.value)}
          />
          <LocationFilter
            value={locationFilter()}
            onChange={setLocationFilter}
            boxes={facets().boxes}
            unlocatedCount={facets().unlocatedCount}
          />
          <select class="inv-select" value={statusFilter()} onChange={(e) => setStatusFilter(e.currentTarget.value)}>
            <option value="">All statuses</option>
            <option value="active">Live</option>
            <option value="paused">Paused</option>
          </select>
          <select class="inv-select" value={condFilter()} onChange={(e) => setCondFilter(e.currentTarget.value)}>
            <option value="">Any cond</option>
            <For each={facets().conditions}>{(c) => <option value={c}>{c}</option>}</For>
          </select>
          <select class="inv-select" value={langFilter()} onChange={(e) => setLangFilter(e.currentTarget.value)}>
            <option value="">Any lang</option>
            <For each={facets().languages}>{(l) => <option value={l}>{l}</option>}</For>
          </select>
        </div>

        <Show
          when={!loading() && filtered().length > 0}
          fallback={
            <Show when={!loading()} fallback={<PtTableSkeleton cols={7} rows={6} label="Loading listings" />}>
              <EmptyDesk title="No listings match" lede="Adjust the filters above to target listings." />
            </Show>
          }
        >
          <div class="pt-table-wrap">
            <table class="pt-table">
              <thead>
                <tr>
                  <th style={{ width: '36px' }} />
                  <th>Card</th>
                  <th>Cond / Lang</th>
                  <th>Location</th>
                  <th>Qty</th>
                  <th>Price</th>
                  <th>Status</th>
                  <th>Diff Preview</th>
                </tr>
              </thead>
              <tbody>
                <For each={filtered().slice(0, 200)}>
                  {(row) => {
                    const id = String(row.id);
                    const isChecked = () => selected().has(id);
                    const plan = () => planById().get(id);
                    const thumb = () => imageSrc({ id: row.cardId, name: row.cardName, imageUrl: row.cardImageUrl }, 'grid');
                    return (
                      <tr class={{ 'is-selected': isChecked() }}>
                        <td>
                          <input type="checkbox" checked={isChecked()} onChange={() => toggleOne(id)} aria-label={`Select ${row.cardName}`} />
                        </td>
                        <td>
                          <div class="pt-card-cell">
                            <Show when={thumb()}>
                              {(src) => <img class="pt-thumb" src={src()} alt="" loading="lazy" />}
                            </Show>
                            <div>
                              <div class="pt-card-title">{row.cardName || row.name}</div>
                              <div class="pt-card-sub">{row.setName} {row.collectorNumber ? `· #${row.collectorNumber}` : ''}</div>
                            </div>
                          </div>
                        </td>
                        <td><span class="pt-pill">{row.condition || 'NM'}</span> <span class="pt-pill">{row.language || 'EN'}</span></td>
                        <td class="pt-mono">{rowLocationText(row) || '—'}</td>
                        <td class="pt-num">×{row.quantityAvailable ?? 1}</td>
                        <td class="pt-num">{row.pricePkn ?? 0} PKN</td>
                        <td>
                          <span class={['pt-pill', String(row.status || 'active') === 'paused' ? 'is-warn' : 'is-ok']}>
                            {String(row.status || 'active') === 'paused' ? 'Paused' : 'Live'}
                          </span>
                        </td>
                        <td>
                          <Show when={plan()} fallback={<span class="pt-card-sub">{isChecked() ? 'No change' : '—'}</span>}>
                            {(p) => <span class="pt-pill is-gold">{p().changes.join(' · ')}</span>}
                          </Show>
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

      <Show when={selectedRows().length > 0 || busy()}>
        <div class="pt-sticky-bar">
          <div>
            <strong>{selectedRows().length} selected</strong> · <strong>{plannedEdits().length} with pending edits</strong>
            <Show when={busy()}>
              <div class="pt-progress" style={{ 'margin-top': '6px', width: '240px' }}>
                <div class="pt-progress-fill" style={{ width: `${progress().total ? (progress().done / progress().total) * 100 : 0}%` }} />
              </div>
            </Show>
          </div>
          <div class="pt-controls">
            <Show
              when={confirmUnlist()}
              fallback={(
                <button type="button" class="btn ghost" disabled={busy()} onClick={() => setConfirmUnlist(true)}>
                  Unlist {selectedRows().length}…
                </button>
              )}
            >
              <button type="button" class="btn ghost" onClick={() => setConfirmUnlist(false)}>Cancel</button>
              <button type="button" class="btn" style={{ background: '#e04f5f', color: '#fff' }} disabled={busy()} onClick={unlistSelected}>
                Confirm unlist {selectedRows().length}
              </button>
            </Show>
            <button type="button" class="btn" disabled={busy() || plannedEdits().length === 0} onClick={applyChanges}>
              {busy() ? `Saving ${progress().done}/${progress().total}…` : `Apply to ${plannedEdits().length} listings`}
            </button>
          </div>
        </div>
      </Show>
    </div>
  );
}

export default function BulkEditStock() {
  const [params] = useSearchParams();
  const preview = () => allowMypokoinPreview(params);
  return (
    <Show when={preview()} fallback={<SignedIn early from="/mypokoin/bulk-edit"><BulkEditStockDesk /></SignedIn>}>
      <BulkEditStockDesk preview />
    </Show>
  );
}
