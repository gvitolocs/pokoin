import { createEffect, createMemo, createSignal, For, Show } from 'solid-js';
import { useSearchParams } from '@solidjs/router';
import {
  fetchAllSellerListings,
  imageSrc,
  updateListing,
} from '@market/api.js';
import {
  defaultRarityFloorConfig,
  evaluateRarityFloors,
  RARITY_TIERS,
  readRarityFloorConfig,
  recordSellerJob,
  saveRarityFloorConfig,
} from '@market/seller-power-tools.js';
import '@market/power-tools.css';
import { Alert, EmptyDesk } from '../components/Desk.jsx';
import { PtTableSkeleton } from '../components/PtSkeleton.jsx';
import SignedIn from '../components/SignedIn.jsx';
import StockNav from '../components/StockNav.jsx';
import { authUid, getBearer } from '../stores/auth.js';
import { allowMypokoinPreview, MYPOKOIN_PREVIEW_BANNER, previewListings } from './mypokoin-preview.js';

function RarityFloorsDesk(props) {
  const uid = () => String(authUid() || '');
  const [config, setConfig] = createSignal(readRarityFloorConfig());
  const [rows, setRows] = createSignal([]);
  const [loading, setLoading] = createSignal(true);
  const [selectedIds, setSelectedIds] = createSignal(new Set());
  const [newProfName, setNewProfName] = createSignal('');
  const [newProfSource, setNewProfSource] = createSignal('cardtrader');
  const [newProfMinRating, setNewProfMinRating] = createSignal(98);

  const [busy, setBusy] = createSignal(false);
  const [progress, setProgress] = createSignal({ done: 0, total: 0 });
  const [error, setError] = createSignal('');
  const [notice, setNotice] = createSignal('');

  createEffect(
    () => (props.preview ? 'preview' : uid()),
    (id) => {
      if (id === 'preview') {
        const list = previewListings().map((r, i) => ({
          ...r,
          rarity: i === 0 ? 'Secret Rare' : (i === 1 ? 'Illustration Rare' : (i === 2 ? 'Holo Rare' : 'Common')),
          pricePkn: i === 0 ? 120 : (i === 1 ? 85 : r.pricePkn),
        }));
        setRows(list);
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

  const audit = createMemo(() => evaluateRarityFloors(rows(), config()));

  function updateConfig(patch) {
    setConfig((prev) => {
      const next = { ...prev, ...patch };
      saveRarityFloorConfig(next);
      return next;
    });
  }

  function setTierFloor(tierId, value) {
    const n = Math.max(0, Math.round(Number(value) || 0));
    setConfig((prev) => {
      const next = { ...prev, floors: { ...prev.floors, [tierId]: n } };
      saveRarityFloorConfig(next);
      return next;
    });
  }

  function resetDefaults() {
    const next = defaultRarityFloorConfig();
    saveRarityFloorConfig(next);
    setConfig(next);
    setNotice('Reset rarity floors and profiles to defaults.');
  }

  function addProfile() {
    const name = newProfName().trim();
    if (!name) return;
    const entry = {
      id: `prof-${Date.now()}`,
      name,
      source: newProfSource(),
      basis: 'offers',
      minSellerRating: Math.min(100, Math.max(80, Number(newProfMinRating()) || 98)),
      excludeOutliers: true,
    };
    updateConfig({
      profiles: [...(config().profiles || []), entry],
      activeProfileId: entry.id,
    });
    setNewProfName('');
    setNotice(`Saved competitor filter profile "${name}".`);
  }

  function removeProfile(id) {
    const list = (config().profiles || []).filter((p) => p.id !== id);
    if (!list.length) return;
    updateConfig({
      profiles: list,
      activeProfileId: config().activeProfileId === id ? list[0].id : config().activeProfileId,
    });
  }

  function toggleViolation(id) {
    const next = new Set(selectedIds());
    if (next.has(id)) next.delete(id);
    else next.add(id);
    setSelectedIds(next);
  }

  const targetViolations = createMemo(() => {
    const sel = selectedIds();
    const list = audit().violations;
    return sel.size > 0 ? list.filter((v) => sel.has(v.id)) : list;
  });

  async function enforceFloors() {
    const targets = targetViolations();
    if (!targets.length || busy()) return;
    setError('');
    setNotice('');
    if (props.preview) {
      setNotice(`Preview mode: would ${config().action === 'pause' ? 'pause' : 'raise to floor'} ${targets.length} listings (+${audit().totalReclaimPkn.toLocaleString('en-US')} PKN protected).`);
      return;
    }

    const startedAt = Date.now();
    setBusy(true);
    setProgress({ done: 0, total: targets.length });
    const errors = [];
    let succeeded = 0;
    const patchMap = new Map();

    try {
      const token = await getBearer();
      for (let i = 0; i < targets.length; i += 1) {
        const v = targets[i];
        const body = v.action === 'pause'
          ? { status: 'paused' }
          : { pricePkn: v.floorPkn };
        try {
          await updateListing(v.id, body, token);
          patchMap.set(v.id, body);
          succeeded += 1;
        } catch (err) {
          errors.push(`${v.row.cardName || v.id}: ${err.message || 'failed'}`);
        }
        setProgress({ done: i + 1, total: targets.length });
      }
      if (patchMap.size) {
        setRows((prev) => prev.map((r) => {
          const p = patchMap.get(String(r.id));
          return p ? { ...r, ...p } : r;
        }));
        setSelectedIds(new Set());
      }
      recordSellerJob({
        kind: 'price',
        title: `Rarity Floor Enforcement (${config().action})`,
        channel: 'Pokoin + CardTrader',
        total: targets.length,
        succeeded,
        failed: errors.length,
        durationMs: Date.now() - startedAt,
        summary: `${config().action === 'pause' ? 'Paused' : 'Clamped'} ${succeeded}/${targets.length} under-floor listings`,
        errors,
      });
      if (succeeded) {
        setNotice(`${config().action === 'pause' ? 'Paused' : 'Raised to rarity floor'} ${succeeded} listings.`);
      }
      if (errors.length) setError(`${errors.length} failed: ${errors.slice(0, 3).join(' · ')}`);
    } catch (err) {
      setError(err.message || 'Floor enforcement failed.');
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
        title="Rarity Floors & Guardrails"
        lede="Protect every rarity tier with minimum price floors, foil multipliers, competitor filter profiles, and 1-click live inventory enforcement."
      >
        <a class="btn ghost" href="/mypokoin/pricer">Pricer & Bot</a>
        <button type="button" class="btn ghost" onClick={resetDefaults}>Reset defaults</button>
      </StockNav>

      <Alert>{error()}</Alert>
      <Show when={notice()}>
        <div class="pt-note-ok" role="status">{notice()}</div>
      </Show>

      <div class="pt-summary">
        <div class="pt-stat is-ok">
          <strong>{audit().safeCount.toLocaleString('en-US')}</strong>
          <span>Protected listings</span>
        </div>
        <div class={['pt-stat', audit().violations.length > 0 ? 'is-warn' : 'is-ok']}>
          <strong>{audit().violations.length.toLocaleString('en-US')}</strong>
          <span>Below rarity floor</span>
        </div>
        <div class="pt-stat is-gold">
          <strong>+{audit().totalReclaimPkn.toLocaleString('en-US')} PKN</strong>
          <span>Value reclaimed if clamped</span>
        </div>
        <div class="pt-stat">
          <strong>{config().maxDropPct}%</strong>
          <span>Max drop guardrail</span>
        </div>
      </div>

      <section class="pt-card">
        <div class="pt-card-head">
          <div>
            <h2>1. Per-Rarity Minimum Price Matrix</h2>
            <p>Floors save automatically and audit your entire live book in real time.</p>
          </div>
          <div class="pt-controls">
            <div class="pt-field">
              <label for="rf-foil">Foil / Reverse ×</label>
              <input
                id="rf-foil"
                class="pt-input"
                type="number"
                step="0.05"
                min="1"
                max="5"
                value={config().foilMultiplier}
                onInput={(e) => updateConfig({ foilMultiplier: Number(e.currentTarget.value) || 1 })}
              />
            </div>
            <div class="pt-field">
              <label for="rf-1st">1st Ed ×</label>
              <input
                id="rf-1st"
                class="pt-input"
                type="number"
                step="0.05"
                min="1"
                max="10"
                value={config().firstEdMultiplier}
                onInput={(e) => updateConfig({ firstEdMultiplier: Number(e.currentTarget.value) || 1 })}
              />
            </div>
            <div class="pt-field">
              <label for="rf-drop">Max drop %</label>
              <input
                id="rf-drop"
                class="pt-input"
                type="number"
                min="5"
                max="90"
                value={config().maxDropPct}
                onInput={(e) => updateConfig({ maxDropPct: Number(e.currentTarget.value) || 25 })}
              />
            </div>
            <div class="pt-field">
              <label for="rf-act">When below floor</label>
              <select
                id="rf-act"
                class="pt-select"
                value={config().action}
                onChange={(e) => updateConfig({ action: e.currentTarget.value })}
              >
                <option value="clamp">Raise price to floor</option>
                <option value="pause">Pause listing</option>
              </select>
            </div>
          </div>
        </div>

        <div class="pt-matrix">
          <For each={audit().tiers}>
            {(tier) => (
              <div class="pt-tier-card">
                <div class="pt-tier-head">
                  <span class="pt-tier-title">
                    <span class="pt-tier-dot" style={{ background: tier.color }} />
                    {tier.label}
                  </span>
                  <span class={['pt-pill', tier.violated > 0 ? 'is-warn' : '']}>
                    {tier.violated > 0 ? `${tier.violated} below` : `${tier.count} ok`}
                  </span>
                </div>
                <div class="pt-tier-row">
                  <span class="pt-card-sub">Min floor (PKN)</span>
                  <input
                    type="number"
                    min="0"
                    aria-label={`${tier.label} minimum PKN`}
                    value={config().floors[tier.id] ?? tier.defaultMinPkn}
                    onInput={(e) => setTierFloor(tier.id, e.currentTarget.value)}
                  />
                </div>
              </div>
            )}
          </For>
        </div>
      </section>

      <section class="pt-card">
        <div class="pt-card-head">
          <div>
            <h2>2. Competitor Filter Profiles</h2>
            <p>Reusable market-comp profiles for undercutting verified sellers without chasing outliers.</p>
          </div>
        </div>
        <div class="pt-tabs">
          <For each={config().profiles || []}>
            {(prof) => (
              <button
                type="button"
                class={['pt-tab', { on: config().activeProfileId === prof.id }]}
                onClick={() => updateConfig({ activeProfileId: prof.id })}
              >
                <span>{prof.name}</span>
                <b>{prof.source} · ≥{prof.minSellerRating}%</b>
                <Show when={(config().profiles || []).length > 1}>
                  <span
                    role="button"
                    aria-label={`Remove ${prof.name}`}
                    style={{ 'margin-left': '4px', opacity: 0.7 }}
                    onClick={(e) => { e.stopPropagation(); removeProfile(prof.id); }}
                  >×</span>
                </Show>
              </button>
            )}
          </For>
        </div>
        <div class="pt-controls">
          <div class="pt-field is-grow">
            <label for="rf-pname">New profile name</label>
            <input id="rf-pname" class="pt-input" placeholder="e.g. Verified EU Top 5%" value={newProfName()} onInput={(e) => setNewProfName(e.currentTarget.value)} />
          </div>
          <div class="pt-field">
            <label for="rf-psrc">Market source</label>
            <select id="rf-psrc" class="pt-select" value={newProfSource()} onChange={(e) => setNewProfSource(e.currentTarget.value)}>
              <option value="cardtrader">CardTrader</option>
              <option value="cardmarketpro">Cardmarket Pro</option>
              <option value="pokoin">Pokoin</option>
              <option value="tcgplayer">TCGPlayer</option>
            </select>
          </div>
          <div class="pt-field">
            <label for="rf-prat">Min seller rating %</label>
            <input id="rf-prat" class="pt-input" type="number" min="80" max="100" value={newProfMinRating()} onInput={(e) => setNewProfMinRating(Number(e.currentTarget.value) || 98)} />
          </div>
          <button type="button" class="btn ghost" onClick={addProfile}>Save profile</button>
        </div>
      </section>

      <section class="pt-card">
        <div class="pt-card-head">
          <div>
            <h2>3. Live Under-Floor Audit</h2>
            <p>Listings currently priced below their rarity floor (including foil / 1st Ed multipliers).</p>
          </div>
          <Show when={audit().violations.length > 0}>
            <button type="button" class="btn" disabled={busy()} onClick={enforceFloors}>
              {busy()
                ? `Enforcing ${progress().done}/${progress().total}…`
                : `${config().action === 'pause' ? 'Pause' : 'Clamp'} ${targetViolations().length} listings`}
            </button>
          </Show>
        </div>

        <Show
          when={!loading() && audit().violations.length > 0}
          fallback={
            <Show when={!loading()} fallback={<PtTableSkeleton cols={6} rows={5} label="Auditing rarity floors" />}>
              <EmptyDesk
                title="All live listings respect your rarity floors"
                lede="Increase a tier floor above to tighten protection, or adjust your Pricer Bot strategies."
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
                  <th>Rarity Tier</th>
                  <th>Current</th>
                  <th>Floor</th>
                  <th>Delta</th>
                  <th>Action</th>
                </tr>
              </thead>
              <tbody>
                <For each={audit().violations.slice(0, 200)}>
                  {(v) => {
                    const thumb = () => imageSrc({ id: v.row.cardId, name: v.row.cardName, imageUrl: v.row.cardImageUrl }, 'grid');
                    return (
                      <tr class={{ 'is-selected': selectedIds().has(v.id) }}>
                        <td>
                          <input type="checkbox" checked={selectedIds().has(v.id)} onChange={() => toggleViolation(v.id)} aria-label={`Select ${v.row.cardName}`} />
                        </td>
                        <td>
                          <div class="pt-card-cell">
                            <Show when={thumb()}>
                              {(src) => <img class="pt-thumb" src={src()} alt="" loading="lazy" />}
                            </Show>
                            <div>
                              <div class="pt-card-title">{v.row.cardName || v.row.name}</div>
                              <div class="pt-card-sub">{v.row.setName} · ×{v.qty}</div>
                            </div>
                          </div>
                        </td>
                        <td><span class="pt-pill">{v.tierLabel}</span></td>
                        <td class="pt-num">{v.currentPkn} PKN</td>
                        <td class="pt-num"><strong>{v.floorPkn} PKN</strong></td>
                        <td><span class="pt-pill is-gold">+{v.deltaPkn} PKN</span></td>
                        <td>
                          <span class={['pt-pill', v.action === 'pause' ? 'is-warn' : 'is-ok']}>
                            {v.action === 'pause' ? 'Pause' : 'Clamp up'}
                          </span>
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

export default function RarityFloors() {
  const [params] = useSearchParams();
  const preview = () => allowMypokoinPreview(params);
  return (
    <Show when={preview()} fallback={<SignedIn early from="/mypokoin/rarity-floors"><RarityFloorsDesk /></SignedIn>}>
      <RarityFloorsDesk preview />
    </Show>
  );
}
