import { createEffect, createMemo, createSignal, For, Show } from 'solid-js';
import { useSearchParams } from '@solidjs/router';
import {
  createListing,
  fetchAllSellerListings,
  fetchExpansion,
  fetchExpansions,
  fetchSellerSettings,
  imageSrc,
} from '@market/api.js';
import {
  buildExpansionBatchRows,
  recordSellerJob,
} from '@market/seller-power-tools.js';
import '@market/power-tools.css';
import { Alert, EmptyDesk } from '../components/Desk.jsx';
import { PtTableSkeleton } from '../components/PtSkeleton.jsx';
import SignedIn from '../components/SignedIn.jsx';
import StockNav from '../components/StockNav.jsx';
import { accountProfile } from '../stores/account.js';
import { authUid, authUser, getBearer } from '../stores/auth.js';
import { allowMypokoinPreview, MYPOKOIN_PREVIEW_BANNER, previewListings } from './mypokoin-preview.js';

const CONDITIONS = ['NM', 'SP', 'MP', 'PL', 'PO'];
const LANGUAGES = ['EN', 'IT', 'JP', 'DE', 'FR', 'ES', 'PT', 'KO', 'ZH'];

const PREVIEW_SETS = [
  { slug: 'pokemon-card-151', name: 'Pokémon Card 151', cardCount: 207 },
  { slug: 'obsidian-flames', name: 'Obsidian Flames', cardCount: 230 },
  { slug: 'cosmic-eclipse', name: 'Cosmic Eclipse', cardCount: 271 },
];

const PREVIEW_CARDS = [
  { id: 'prev-1', name: 'Bulbasaur', number: '001/165', rarity: 'Common', marketPkn: 12, set: 'Pokémon Card 151' },
  { id: 'prev-2', name: 'Charmander', number: '004/165', rarity: 'Common', marketPkn: 18, set: 'Pokémon Card 151' },
  { id: 'prev-3', name: 'Squirtle', number: '007/165', rarity: 'Common', marketPkn: 16, set: 'Pokémon Card 151' },
  { id: 'prev-4', name: 'Pikachu', number: '025/165', rarity: 'Uncommon', marketPkn: 35, set: 'Pokémon Card 151' },
  { id: 'prev-5', name: 'Snorlax', number: '181/165', rarity: 'Illustration Rare', marketPkn: 165, set: 'Pokémon Card 151' },
  { id: 'prev-6', name: 'Charizard ex', number: '199/165', rarity: 'Special Illustration Rare', marketPkn: 2800, set: 'Pokémon Card 151' },
];

function ExpansionBulkDesk(props) {
  const uid = () => String(authUid() || '');
  const [sets, setSets] = createSignal([]);
  const [setSearch, setSetSearch] = createSignal('');
  const [selectedSlug, setSelectedSlug] = createSignal('');
  const [cards, setCards] = createSignal([]);
  const [loadingSet, setLoadingSet] = createSignal(false);
  const [existingByCardId, setExistingByCardId] = createSignal(new Map());
  const [shipFrom, setShipFrom] = createSignal('DK');

  // Checklist filters & quantities
  const [cardQuery, setCardQuery] = createSignal('');
  const [rarityFilter, setRarityFilter] = createSignal('');
  const [onlyEntered, setOnlyEntered] = createSignal(false);
  const [quantities, setQuantities] = createSignal({});

  // Shared intake defaults
  const [condition, setCondition] = createSignal('NM');
  const [language, setLanguage] = createSignal('EN');
  const [foil, setFoil] = createSignal('standard');
  const [firstEdition, setFirstEdition] = createSignal(false);
  const [locationBox, setLocationBox] = createSignal('');
  const [sequentialSlots, setSequentialSlots] = createSignal(true);
  const [stackSize, setStackSize] = createSignal(50);
  const [startStack, setStartStack] = createSignal(1);
  const [priceMode, setPriceMode] = createSignal('market');
  const [pctAdjust, setPctAdjust] = createSignal(0);
  const [flatPricePkn, setFlatPricePkn] = createSignal(20);
  const [floorPkn, setFloorPkn] = createSignal(4);

  const [submitting, setSubmitting] = createSignal(false);
  const [progress, setProgress] = createSignal({ done: 0, total: 0 });
  const [error, setError] = createSignal('');
  const [notice, setNotice] = createSignal('');

  // Load expansion index & seller's current stock counts
  createEffect(
    () => (props.preview ? 'preview' : uid()),
    (id) => {
      if (id === 'preview') {
        setSets(PREVIEW_SETS);
        setSelectedSlug(PREVIEW_SETS[0].slug);
        setCards(PREVIEW_CARDS);
        const inv = previewListings();
        const map = new Map();
        for (const r of inv) {
          const cid = String(r.cardId || '');
          if (cid) map.set(cid, (map.get(cid) || 0) + (Number(r.quantityAvailable) || 1));
        }
        map.set('prev-5', 2);
        setExistingByCardId(map);
        setQuantities({ 'prev-1': 2, 'prev-5': 1 });
        return undefined;
      }
      if (!id) return undefined;
      let cancelled = false;
      fetchExpansions({ limit: 500 })
        .then((res) => {
          if (cancelled) return;
          const list = Array.isArray(res?.expansions) ? res.expansions : (Array.isArray(res) ? res : []);
          const normalized = list
            .map((e) => ({
              slug: e.slug || e.id || '',
              name: e.name || e.title || e.slug || '',
              cardCount: Number(e.cardCount ?? e.count ?? 0) || 0,
            }))
            .filter((e) => e.slug && e.name);
          setSets(normalized);
          if (normalized.length && !selectedSlug()) setSelectedSlug(normalized[0].slug);
        })
        .catch((err) => {
          if (!cancelled) setError(err.message || 'Could not load expansions.');
        });

      getBearer()
        .then(async (token) => {
          const [listings, settings] = await Promise.all([
            fetchAllSellerListings(id, token).catch(() => []),
            fetchSellerSettings(token).catch(() => ({})),
          ]);
          if (cancelled) return;
          const map = new Map();
          for (const row of listings) {
            if (String(row?.status || 'active').toLowerCase() !== 'active') continue;
            const cid = String(row?.cardId || row?.card_id || '');
            if (cid) map.set(cid, (map.get(cid) || 0) + Math.max(1, Number(row?.quantityAvailable ?? 1) || 1));
          }
          setExistingByCardId(map);
          const cc = String(settings?.shipFromCountry || settings?.country || '').trim().toUpperCase();
          if (/^[A-Z]{2}$/.test(cc) && cc !== 'EU') setShipFrom(cc);
        })
        .catch(() => {});

      return () => { cancelled = true; };
    },
  );

  // Load selected expansion cards
  createEffect(
    () => [props.preview, selectedSlug()],
    ([isPreview, slug]) => {
      if (isPreview || !slug) return undefined;
      let cancelled = false;
      setLoadingSet(true);
      setError('');
      fetchExpansion({ slug, limit: 500 })
        .then((res) => {
          if (cancelled) return;
          const raw = Array.isArray(res?.cards) ? res.cards : [];
          setCards(raw.map((c) => ({
            id: String(c.id ?? c.cardId ?? ''),
            name: c.name || c.cardName || 'Card',
            number: c.number || c.collectorNumber || c.collector_number || '',
            rarity: c.rarity || '',
            imageUrl: c.imageUrl || c.cardImageUrl || '',
            set: c.set || c.setName || res?.expansionName || slug,
            marketPkn: Number(c.marketPkn ?? c.cheapestPricePkn ?? c.lastMedianPkn ?? c.pricePkn ?? 0) || 0,
          })).filter((c) => c.id));
        })
        .catch((err) => {
          if (!cancelled) setError(err.message || 'Could not load expansion checklist.');
        })
        .finally(() => {
          if (!cancelled) setLoadingSet(false);
        });
      return () => { cancelled = true; };
    },
  );

  const filteredSets = createMemo(() => {
    const q = setSearch().trim().toLowerCase();
    if (!q) return sets().slice(0, 120);
    return sets().filter((s) => s.name.toLowerCase().includes(q) || s.slug.toLowerCase().includes(q)).slice(0, 120);
  });

  const rarities = createMemo(() => {
    const set = new Set();
    for (const c of cards()) if (c.rarity) set.add(c.rarity);
    return [...set].sort();
  });

  const visibleCards = createMemo(() => {
    const q = cardQuery().trim().toLowerCase();
    const rar = rarityFilter();
    const only = onlyEntered();
    const qMap = quantities();
    return cards().filter((c) => {
      if (only && !(Number(qMap[c.id]) > 0)) return false;
      if (rar && c.rarity !== rar) return false;
      if (q) {
        const hay = `${c.name} ${c.number} ${c.rarity}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  });

  const batch = createMemo(() => buildExpansionBatchRows(
    cards(),
    quantities(),
    {
      condition: condition(),
      language: language(),
      foil: foil(),
      firstEdition: firstEdition(),
      location: locationBox(),
      sequentialSlots: sequentialSlots(),
      stackSize: stackSize(),
      startStack: startStack(),
      startPosition: 1,
      priceMode: priceMode(),
      pctAdjust: pctAdjust(),
      flatPricePkn: flatPricePkn(),
      floorPkn: floorPkn(),
    },
    existingByCardId(),
  ));

  function setCardQty(cardId, nextVal) {
    const n = Math.max(0, Math.min(999, Math.trunc(Number(nextVal) || 0)));
    setQuantities((prev) => ({ ...prev, [cardId]: n }));
  }

  async function submitBatch() {
    const plan = batch();
    if (!plan.rows.length || submitting()) return;
    setError('');
    setNotice('');

    if (props.preview) {
      setNotice(`Preview mode: would create ${plan.rows.length} listings (${plan.totalCards} cards, ${plan.totalPkn.toLocaleString('en-US')} PKN).`);
      return;
    }

    const startedAt = Date.now();
    setSubmitting(true);
    setProgress({ done: 0, total: plan.rows.length });
    const errors = [];
    let succeeded = 0;

    try {
      const token = await getBearer();
      const profile = accountProfile();
      const sellerName = profile?.username || profile?.displayName || authUser()?.displayName || 'Pokoin seller';

      for (let i = 0; i < plan.rows.length; i += 1) {
        const item = plan.rows[i];
        try {
          await createListing({
            cardId: item.cardId,
            sellerName,
            sellerCountry: shipFrom(),
            shipFromCountry: shipFrom(),
            condition: item.condition,
            language: item.language,
            pricePkn: item.pricePkn,
            quantityAvailable: item.qty,
            reverse: item.reverse,
            firstEdition: item.firstEdition,
            foilState: item.foilState,
            location: item.location,
            source: 'expansion_bulk',
          }, token);
          succeeded += 1;
        } catch (err) {
          errors.push(`${item.card.name} (#${item.card.number}): ${err.message || 'failed'}`);
        }
        setProgress({ done: i + 1, total: plan.rows.length });
      }

      const activeSetName = sets().find((s) => s.slug === selectedSlug())?.name || selectedSlug();
      recordSellerJob({
        kind: 'quantity',
        title: `By-Expansion Bulk · ${activeSetName}`,
        channel: 'Pokoin',
        total: plan.rows.length,
        succeeded,
        failed: errors.length,
        durationMs: Date.now() - startedAt,
        summary: `Listed ${succeeded}/${plan.rows.length} rows (${plan.totalCards} cards)`,
        errors,
      });

      if (succeeded > 0) {
        setNotice(`Listed ${succeeded} of ${plan.rows.length} cards (${plan.totalCards} copies) to MyPokoin.`);
        setQuantities({});
      }
      if (errors.length) {
        setError(`${errors.length} failed: ${errors.slice(0, 3).join(' · ')}`);
      }
    } catch (err) {
      setError(err.message || 'Could not submit expansion batch.');
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <div class="page desk pt-page">
      <Show when={props.preview}>
        <p class="scan-preview-banner" role="status">{MYPOKOIN_PREVIEW_BANNER}</p>
      </Show>
      <StockNav
        title="By-Expansion Bulk"
        lede="Select any expansion, enter quantities across the full checklist with Tab/Enter speed, and list directly to MyPokoin."
      >
        <a class="btn ghost" href="/dashboard/scan">Scan Desk</a>
        <a class="btn ghost" href="/mypokoin">Listings</a>
      </StockNav>

      <Alert>{error()}</Alert>
      <Show when={notice()}>
        <div class="pt-note-ok" role="status">{notice()}</div>
      </Show>

      <div class="pt-summary">
        <div class="pt-stat">
          <strong>{cards().length.toLocaleString('en-US')}</strong>
          <span>Cards in set</span>
        </div>
        <div class="pt-stat is-gold">
          <strong>{batch().totalCards.toLocaleString('en-US')}</strong>
          <span>Cards staged ({batch().rows.length} rows)</span>
        </div>
        <div class="pt-stat is-ok">
          <strong>{batch().totalPkn.toLocaleString('en-US')} PKN</strong>
          <span>Estimated batch value</span>
        </div>
        <div class="pt-stat">
          <strong>{existingByCardId().size.toLocaleString('en-US')}</strong>
          <span>Unique cards already in stock</span>
        </div>
      </div>

      <section class="pt-card">
        <div class="pt-card-head">
          <div>
            <h2>1. Pick Expansion & Shared Defaults</h2>
            <p>Applied to every row with Qty &gt; 0. Existing stock is badged inline so you never duplicate blindly.</p>
          </div>
        </div>
        <div class="pt-controls">
          <div class="pt-field is-grow">
            <label for="exp-search">Filter sets</label>
            <input
              id="exp-search"
              class="pt-input"
              type="search"
              placeholder="Search expansion name…"
              value={setSearch()}
              onInput={(e) => setSetSearch(e.currentTarget.value)}
            />
          </div>
          <div class="pt-field is-grow">
            <label for="exp-select">Expansion</label>
            <select
              id="exp-select"
              class="pt-select"
              value={selectedSlug()}
              onChange={(e) => {
                setSelectedSlug(e.currentTarget.value);
                setQuantities({});
                setRarityFilter('');
              }}
            >
              <For each={filteredSets()}>
                {(s) => <option value={s.slug}>{s.name}{s.cardCount ? ` (${s.cardCount})` : ''}</option>}
              </For>
            </select>
          </div>
          <div class="pt-field">
            <label for="exp-cond">Condition</label>
            <select id="exp-cond" class="pt-select" value={condition()} onChange={(e) => setCondition(e.currentTarget.value)}>
              <For each={CONDITIONS}>{(c) => <option value={c}>{c}</option>}</For>
            </select>
          </div>
          <div class="pt-field">
            <label for="exp-lang">Language</label>
            <select id="exp-lang" class="pt-select" value={language()} onChange={(e) => setLanguage(e.currentTarget.value)}>
              <For each={LANGUAGES}>{(l) => <option value={l}>{l}</option>}</For>
            </select>
          </div>
          <div class="pt-field">
            <label for="exp-foil">Finish</label>
            <select id="exp-foil" class="pt-select" value={foil()} onChange={(e) => setFoil(e.currentTarget.value)}>
              <option value="standard">Standard</option>
              <option value="reverse">Reverse Holo</option>
              <option value="holo">Holo</option>
            </select>
          </div>
          <div class="pt-field">
            <label for="exp-loc">Location box</label>
            <input
              id="exp-loc"
              class="pt-input"
              placeholder="No location (optional)"
              value={locationBox()}
              onInput={(e) => setLocationBox(e.currentTarget.value)}
            />
          </div>
          <div class="pt-field">
            <label for="exp-stack">Cards / stack</label>
            <input
              id="exp-stack"
              class="pt-input"
              type="number"
              min="1"
              max="500"
              value={stackSize()}
              onInput={(e) => setStackSize(Number(e.currentTarget.value) || 1)}
            />
          </div>
          <div class="pt-field">
            <label for="exp-price-mode">Pricing</label>
            <select id="exp-price-mode" class="pt-select" value={priceMode()} onChange={(e) => setPriceMode(e.currentTarget.value)}>
              <option value="market">Market price</option>
              <option value="flat">Flat price (PKN)</option>
            </select>
          </div>
          <Show
            when={priceMode() === 'market'}
            fallback={(
              <div class="pt-field">
                <label for="exp-flat">Flat PKN</label>
                <input id="exp-flat" class="pt-input" type="number" min="1" value={flatPricePkn()} onInput={(e) => setFlatPricePkn(Number(e.currentTarget.value) || 1)} />
              </div>
            )}
          >
            <div class="pt-field">
              <label for="exp-pct">Adjust %</label>
              <input id="exp-pct" class="pt-input" type="number" min="-80" max="300" value={pctAdjust()} onInput={(e) => setPctAdjust(Number(e.currentTarget.value) || 0)} />
            </div>
          </Show>
          <div class="pt-field">
            <label for="exp-floor">Min floor PKN</label>
            <input id="exp-floor" class="pt-input" type="number" min="1" value={floorPkn()} onInput={(e) => setFloorPkn(Number(e.currentTarget.value) || 1)} />
          </div>
        </div>
        <div class="pt-controls">
          <label class="pt-check-row">
            <input type="checkbox" checked={firstEdition()} onChange={(e) => setFirstEdition(e.currentTarget.checked)} />
            <span>1st Edition</span>
          </label>
          <label class="pt-check-row">
            <input type="checkbox" checked={sequentialSlots()} onChange={(e) => setSequentialSlots(e.currentTarget.checked)} />
            <span>Auto-assign sequential box·stack·slot</span>
          </label>
        </div>
      </section>

      <section class="pt-card">
        <div class="pt-card-head">
          <div>
            <h2>2. Expansion Checklist</h2>
            <p>Jump by card name or collector number (e.g. 181 or Charizard) and enter quantities inline.</p>
          </div>
          <div class="pt-controls">
            <input
              class="pt-input"
              type="search"
              placeholder="Jump to # or card name…"
              value={cardQuery()}
              onInput={(e) => setCardQuery(e.currentTarget.value)}
            />
            <Show when={rarities().length > 1}>
              <select class="pt-select" value={rarityFilter()} onChange={(e) => setRarityFilter(e.currentTarget.value)}>
                <option value="">All rarities</option>
                <For each={rarities()}>{(r) => <option value={r}>{r}</option>}</For>
              </select>
            </Show>
            <button
              type="button"
              class={['pt-tab', { on: onlyEntered() }]}
              onClick={() => setOnlyEntered((v) => !v)}
            >
              Staged only <b>{batch().rows.length}</b>
            </button>
          </div>
        </div>

        <Show
          when={!loadingSet() && visibleCards().length > 0}
          fallback={
            <Show when={!loadingSet()} fallback={<PtTableSkeleton cols={6} rows={8} label="Loading expansion checklist" />}>
              <EmptyDesk title="No cards match this filter" lede="Clear the search or switch expansion above." />
            </Show>
          }
        >
          <div class="pt-table-wrap">
            <table class="pt-table">
              <thead>
                <tr>
                  <th>#</th>
                  <th>Card</th>
                  <th>Rarity</th>
                  <th>Stock</th>
                  <th>Market</th>
                  <th>Qty to list</th>
                </tr>
              </thead>
              <tbody>
                <For each={visibleCards().slice(0, 250)}>
                  {(card) => {
                    const qty = () => Number(quantities()[card.id]) || 0;
                    const inStock = () => Number(existingByCardId().get(card.id)) || 0;
                    const thumb = () => imageSrc({ id: card.id, name: card.name, imageUrl: card.imageUrl }, 'grid');
                    return (
                      <tr class={{ 'is-selected': qty() > 0 }}>
                        <td class="pt-mono">{card.number || '—'}</td>
                        <td>
                          <div class="pt-card-cell">
                            <Show when={thumb()}>
                              {(src) => <img class="pt-thumb" src={src()} alt="" loading="lazy" />}
                            </Show>
                            <div>
                              <div class="pt-card-title">{card.name}</div>
                              <div class="pt-card-sub">{card.set}</div>
                            </div>
                          </div>
                        </td>
                        <td><span class="pt-pill">{card.rarity || 'Card'}</span></td>
                        <td>
                          <Show when={inStock() > 0} fallback={<span class="pt-card-sub">—</span>}>
                            <span class="pt-pill is-cyan">In stock ×{inStock()}</span>
                          </Show>
                        </td>
                        <td class="pt-num">{card.marketPkn > 0 ? `${card.marketPkn} PKN` : '—'}</td>
                        <td>
                          <div class="pt-qty-stepper">
                            <button type="button" aria-label={`Decrease ${card.name}`} onClick={() => setCardQty(card.id, qty() - 1)}>−</button>
                            <input
                              type="number"
                              min="0"
                              max="999"
                              aria-label={`Quantity for ${card.name}`}
                              value={qty() || ''}
                              placeholder="0"
                              onInput={(e) => setCardQty(card.id, e.currentTarget.value)}
                            />
                            <button type="button" aria-label={`Increase ${card.name}`} onClick={() => setCardQty(card.id, qty() + 1)}>+</button>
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
      </section>

      <Show when={batch().rows.length > 0 || submitting()}>
        <div class="pt-sticky-bar">
          <div>
            <strong>{batch().totalCards} cards</strong> across <strong>{batch().rows.length} rows</strong> · est. <strong>{batch().totalPkn.toLocaleString('en-US')} PKN</strong>
            <Show when={submitting()}>
              <div class="pt-progress" style={{ 'margin-top': '6px', width: '240px' }}>
                <div class="pt-progress-fill" style={{ width: `${progress().total ? (progress().done / progress().total) * 100 : 0}%` }} />
              </div>
            </Show>
          </div>
          <div class="pt-controls">
            <button type="button" class="btn ghost" disabled={submitting()} onClick={() => setQuantities({})}>Clear all</button>
            <button type="button" class="btn" disabled={submitting()} onClick={submitBatch}>
              {submitting() ? `Listing ${progress().done}/${progress().total}…` : `List ${batch().rows.length} rows now`}
            </button>
          </div>
        </div>
      </Show>
    </div>
  );
}

export default function ExpansionBulk() {
  const [params] = useSearchParams();
  const preview = () => allowMypokoinPreview(params);
  return (
    <Show when={preview()} fallback={<SignedIn early from="/mypokoin/expansion-bulk"><ExpansionBulkDesk /></SignedIn>}>
      <ExpansionBulkDesk preview />
    </Show>
  );
}
