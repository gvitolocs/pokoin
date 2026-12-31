import { createEffect, createMemo, createSignal, For, Show, untrack } from 'solid-js';
import { fetchPriceChecksByGame, fetchSearch, imageSrc } from '@market/api.js';
import { collectionRowMatches, suggestedHoldingAsk } from '@market/collection-holdings.js';
import { game } from '@market/game.js';
import { gridZoomStyle, readGridZoom, writeGridZoom } from '@market/grid-zoom.js';
import { gamePrices, priceCheckGroups, priceGame } from '@market/inventory-price.js';
import { addSafeItem, completeSafeTrade, fetchSafeItems, removeSafeItem, updateSafeItem } from '@market/safe-api.js';
import {
  decodeTradeShare,
  effectiveUnitPkn,
  encodeTradeShare,
  SAFE_CONDITIONS,
  SAFE_LANGUAGES,
  summarizeLiveTrade,
  TRADE_PCT_PRESETS,
} from '@market/safe-trade.js';
import { formatSellerPrice, pknFromPriceInput, priceInputFromPkn } from '@market/seller-currency.js';
import '@market/safe.css';
import { Alert, DeskPanel, EmptyDesk } from '../Desk.jsx';
import GridZoomControl from '../GridZoomControl.jsx';
import ScanImage from '../ScanImage.jsx';
import { getBearer, signedIn } from '../../stores/auth.js';
import { sellerCurrency } from '../../stores/buyer.js';
import { createViewMorph } from '../../lib/view-morph.js';

function cardLabel(row) {
  return row?.cardName || row?.name || row?.cardId || 'Card';
}

function setLine(row) {
  return [row?.setName, row?.collectorNumber].filter(Boolean).join(' · ');
}

function cardPicture(row) {
  return imageSrc({
    id: row?.cardId || row?.blueprintId || row?.card_id,
    imageUrl: row?.cardImageUrl || row?.imageUrl || row?.image_url || row?.heroImageUrl || '',
    heroImageUrl: row?.heroImageUrl || row?.cardImageUrl || row?.imageUrl || '',
  }, 'hero');
}

function facetOptions(list) {
  const conditions = new Set();
  const languages = new Set();
  for (const row of list || []) {
    if (row?.condition) conditions.add(String(row.condition).toUpperCase());
    if (row?.language) languages.add(String(row.language).toUpperCase());
  }
  return { conditions: [...conditions].sort(), languages: [...languages].sort() };
}

function CardQuickSearch(props) {
  const [query, setQuery] = createSignal('');
  const [hits, setHits] = createSignal([]);
  const [searching, setSearching] = createSignal(false);
  let timer = null;
  let seq = 0;

  function onInput(value) {
    setQuery(value);
    clearTimeout(timer);
    const trimmed = value.trim();
    if (trimmed.length < 2) {
      setHits([]);
      setSearching(false);
      return;
    }
    const mySeq = ++seq;
    setSearching(true);
    timer = setTimeout(async () => {
      try {
        const res = await fetchSearch({ query: trimmed, limit: 10, game: game().id });
        if (mySeq !== seq) return;
        const cards = Array.isArray(res?.cards) ? res.cards : (Array.isArray(res?.items) ? res.items : []);
        setHits(cards.slice(0, 10));
      } catch (_) {
        if (mySeq === seq) setHits([]);
      } finally {
        if (mySeq === seq) setSearching(false);
      }
    }, 220);
  }

  function pick(card) {
    props.onPick?.({
      cardId: String(card.id || card.cardId || ''),
      blueprintId: String(card.ctId || card.blueprintId || ''),
      marketplaceGame: String(card.game || game().id || 'pokemon'),
      cardName: String(card.displayName || card.name || ''),
      setName: String(card.setName || card.expansionName || ''),
      collectorNumber: String(card.cardNumber || card.collectorNumber || ''),
      cardImageUrl: String(card.cdnImageUrl || card.imageUrl || card.previewImageUrl || ''),
      condition: 'NM',
      language: 'EN',
      foilState: 'standard',
      quantity: 1,
      marketPkn: Number(card.marketPricePkn || card.minPricePkn || 0) || 0,
    });
    setQuery('');
    setHits([]);
  }

  return (
    <div class="safe-search-add">
      <input
        type="search"
        value={query()}
        placeholder={props.placeholder || 'Search card to add…'}
        aria-label={props.placeholder || 'Search card to add'}
        onInput={(e) => onInput(e.currentTarget.value)}
      />
      <Show when={searching()}><span class="muted">Searching…</span></Show>
      <Show when={hits().length > 0}>
        <div class="safe-search-results" role="listbox">
          <For each={hits()}>
            {(card) => (
              <button type="button" class="safe-search-hit" onClick={() => pick(card)}>
                <img
                  src={cardPicture({
                    cardId: card.id || card.cardId,
                    cardImageUrl: card.cdnImageUrl || card.imageUrl || card.previewImageUrl,
                  })}
                  alt=""
                />
                <span class="safe-search-hit-meta">
                  <strong>{card.displayName || card.name}</strong>
                  <span>{[card.setName || card.expansionName, card.cardNumber || card.collectorNumber].filter(Boolean).join(' · ')}</span>
                </span>
              </button>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

/**
 * `/mypokoin/safe`: Trade Safe binder + two-sided Live Trade Valuator.
 * Kept completely separate from Listings and Collection so live traders can
 * value cards side-by-side, apply trade-in %, share a live link, and settle
 * completed trades back into their Safe in one click.
 */
export default function SafeHoldings(props) {
  const initialShared = (() => {
    try {
      const token = typeof window !== 'undefined'
        ? new URLSearchParams(window.location.search).get('trade')
        : '';
      return token ? decodeTradeShare(token) : null;
    } catch (_) {
      return null;
    }
  })();

  const [mode, setMode] = createSignal(initialShared ? 'trade' : 'binder');
  const [items, setItems] = createSignal([]);
  const [loading, setLoading] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal('');
  const [message, setMessage] = createSignal('');

  const [query, setQuery] = createSignal('');
  const [condFilter, setCondFilter] = createSignal('');
  const [langFilter, setLangFilter] = createSignal('');
  const [view, setView] = createSignal('grid');
  const morph = createViewMorph();
  const chooseView = (next) => morph.turn(() => setView(next));
  const [gridZoom, setGridZoom] = createSignal(readGridZoom('collection'));

  // Live market valuations keyed by row id / trade row key -> PKN
  const [marketByKey, setMarketByKey] = createSignal({});

  // Two-sided Live Trade Valuator state
  const [mySide, setMySide] = createSignal(initialShared?.mySide || []);
  const [theirSide, setTheirSide] = createSignal(initialShared?.theirSide || []);
  const [tradePct, setTradePct] = createSignal(initialShared?.tradePct || 100);
  const [shareUrl, setShareUrl] = createSignal('');
  const [copiedShare, setCopiedShare] = createSignal(false);

  const currency = () => sellerCurrency();
  const fmt = (pkn) => formatSellerPrice(pkn, currency());

  async function loadSafe() {
    if (props.preview || !signedIn()) {
      setItems([]);
      return;
    }
    setLoading(true);
    setError('');
    try {
      const tok = await getBearer();
      const data = await fetchSafeItems(tok);
      setItems(Array.isArray(data?.items) ? data.items : []);
    } catch (err) {
      setError(err?.message || 'Could not load your Safe.');
    } finally {
      setLoading(false);
    }
  }

  createEffect(
    () => (signedIn() && !props.preview ? 'load' : ''),
    (flag) => {
      if (flag) void loadSafe();
    },
  );

  // Fetch live market valuations for Safe items + both sides of the Live Trade Valuator.
  const valuationTargets = createMemo(() => {
    const out = [];
    for (const row of items()) out.push({ _k: `safe:${row.id}`, ...row });
    for (const row of mySide()) out.push({ _k: row.key, ...row });
    for (const row of theirSide()) out.push({ _k: row.key, ...row });
    return out;
  });

  const valuationKey = createMemo(() => valuationTargets().map((r) => [
    r._k,
    priceGame(r, game().id),
    r.cardId || r.blueprintId || '',
    r.condition || 'NM',
    r.language || 'EN',
  ].join(':')).join('|'));

  createEffect(
    () => valuationKey(),
    (sig) => {
      if (!sig) return undefined;
      const list = untrack(valuationTargets);
      let cancelled = false;
      (async () => {
        try {
          const gameId = untrack(game).id;
          const groups = priceCheckGroups(list, gameId);
          if (!groups.length) return;
          const tok = signedIn() ? await getBearer().catch(() => '') : '';
          const byGame = await fetchPriceChecksByGame(groups, tok);
          if (cancelled) return;
          const next = { ...untrack(marketByKey) };
          for (const row of list) {
            const pkn = suggestedHoldingAsk(gamePrices(byGame, row, gameId), row);
            if (Number.isFinite(pkn) && pkn > 0) next[row._k] = pkn;
          }
          setMarketByKey(next);
        } catch (_) {
          /* live valuation is best-effort */
        }
      })();
      return () => { cancelled = true; };
    },
  );

  const enrichedItems = createMemo(() => {
    const m = marketByKey();
    return items().map((row) => {
      const marketPkn = m[`safe:${row.id}`] || 0;
      return {
        ...row,
        marketPkn,
        unitPkn: effectiveUnitPkn(row, marketPkn),
      };
    });
  });

  const facets = createMemo(() => facetOptions(enrichedItems()));
  const visibleItems = createMemo(() => enrichedItems().filter((row) => collectionRowMatches(row, {
    query: query(),
    condition: condFilter(),
    language: langFilter(),
  })));

  const myEnriched = createMemo(() => {
    const m = marketByKey();
    return mySide().map((row) => ({
      ...row,
      marketPkn: m[row.key] || row.marketPkn || 0,
    }));
  });
  const theirEnriched = createMemo(() => {
    const m = marketByKey();
    return theirSide().map((row) => ({
      ...row,
      marketPkn: m[row.key] || row.marketPkn || 0,
    }));
  });

  const tradeSummary = createMemo(() => summarizeLiveTrade(
    myEnriched(),
    theirEnriched(),
    { tradePct: tradePct() },
  ));

  const safeTotals = createMemo(() => {
    let cards = 0;
    let totalPkn = 0;
    for (const row of enrichedItems()) {
      const q = Math.max(0, Number(row.quantity) || 0);
      cards += q;
      totalPkn += q * (row.unitPkn || 0);
    }
    return { cards, totalPkn };
  });

  createEffect(
    () => [safeTotals(), tradeSummary()],
    ([tot, trade]) => {
      props.onStats?.({
        cards: tot.cards,
        valuePkn: tot.totalPkn,
        inTrade: trade.myCards + trade.theirCards,
      });
    },
  );

  function addRowToMyTrade(safeRow) {
    setMessage('');
    setMySide((prev) => {
      const idx = prev.findIndex((r) => r.safeItemId && r.safeItemId === safeRow.id);
      if (idx >= 0) {
        const next = [...prev];
        const maxQty = Math.max(1, Number(safeRow.quantity) || 1);
        next[idx] = { ...next[idx], quantity: Math.min(maxQty, next[idx].quantity + 1) };
        return next;
      }
      return [
        ...prev,
        {
          key: `my-${safeRow.id || Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
          safeItemId: safeRow.id || null,
          maxQuantity: safeRow.id ? Math.max(1, Number(safeRow.quantity) || 1) : 99,
          cardId: safeRow.cardId,
          blueprintId: safeRow.blueprintId || '',
          marketplaceGame: safeRow.marketplaceGame || safeRow.game || game().id,
          cardName: safeRow.cardName,
          setName: safeRow.setName || '',
          collectorNumber: safeRow.collectorNumber || '',
          cardImageUrl: safeRow.cardImageUrl || safeRow.imageUrl || '',
          condition: safeRow.condition || 'NM',
          language: safeRow.language || 'EN',
          foilState: safeRow.foilState || 'standard',
          quantity: 1,
          tradeValuePkn: safeRow.tradeValuePkn ?? null,
          marketPkn: safeRow.marketPkn || 0,
        },
      ];
    });
  }

  function addCardToSide(side, card) {
    const entry = {
      key: `${side}-${card.cardId}-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
      safeItemId: null,
      maxQuantity: 99,
      ...card,
      // A card picked from the collection or a desk carries its saved ask.
      tradeValuePkn: card.tradeValuePkn ?? (Number(card.pricePkn) > 0 ? Number(card.pricePkn) : null),
    };
    if (side === 'my') setMySide((prev) => [...prev, entry]);
    else setTheirSide((prev) => [...prev, entry]);
  }

  function patchSideRow(side, key, patch) {
    const setter = side === 'my' ? setMySide : setTheirSide;
    setter((prev) => prev.map((row) => (row.key === key ? { ...row, ...patch } : row)));
  }

  function removeSideRow(side, key) {
    const setter = side === 'my' ? setMySide : setTheirSide;
    setter((prev) => prev.filter((row) => row.key !== key));
  }

  async function onAddToSafe(card) {
    if (!signedIn()) {
      setError('Sign in to add cards to your Safe.');
      return;
    }
    setBusy(true);
    setError('');
    try {
      const tok = await getBearer();
      const res = await addSafeItem(card, tok);
      if (res?.item) setItems((prev) => [res.item, ...prev]);
      setMessage(`Added ${card.cardName} to your Safe.`);
    } catch (err) {
      setError(err?.message || 'Could not add card to Safe.');
    } finally {
      setBusy(false);
    }
  }

  async function onSaveCustomValue(row, rawValue) {
    const trimmed = String(rawValue ?? '').trim();
    const pkn = trimmed === '' ? null : pknFromPriceInput(trimmed, currency());
    if (trimmed !== '' && !(pkn > 0)) return;
    setError('');
    try {
      const tok = await getBearer();
      const res = await updateSafeItem({ itemId: row.id, tradeValuePkn: pkn }, tok);
      if (res?.item) {
        setItems((prev) => prev.map((it) => (it.id === row.id ? res.item : it)));
      }
    } catch (err) {
      setError(err?.message || 'Could not update trade value.');
    }
  }

  async function onRemoveSafeItem(row) {
    setBusy(true);
    setError('');
    try {
      const tok = await getBearer();
      const res = await removeSafeItem({ itemId: row.id, quantity: 1 }, tok);
      if (res.remainingQuantity <= 0) {
        setItems((prev) => prev.filter((it) => it.id !== row.id));
      } else {
        setItems((prev) => prev.map((it) => (it.id === row.id ? { ...it, quantity: res.remainingQuantity } : it)));
      }
    } catch (err) {
      setError(err?.message || 'Could not remove card from Safe.');
    } finally {
      setBusy(false);
    }
  }

  function onShareTrade() {
    const token = encodeTradeShare({
      mySide: myEnriched(),
      theirSide: theirEnriched(),
      tradePct: tradePct(),
    });
    const url = `${window.location.origin}/mypokoin/safe?trade=${token}`;
    setShareUrl(url);
    setCopiedShare(false);
    try {
      navigator.clipboard?.writeText(url).then(() => setCopiedShare(true)).catch(() => {});
    } catch (_) { /* ignore */ }
  }

  async function onCompleteTrade() {
    if (!signedIn()) {
      setError('Sign in to record a completed trade in your Safe.');
      return;
    }
    const given = myEnriched()
      .filter((r) => r.safeItemId)
      .map((r) => ({ id: r.safeItemId, quantity: r.quantity }));
    const received = theirEnriched().map((r) => ({
      cardId: r.cardId,
      marketplaceGame: r.marketplaceGame || game().id,
      cardName: r.cardName,
      setName: r.setName,
      collectorNumber: r.collectorNumber,
      cardImageUrl: r.cardImageUrl,
      condition: r.condition,
      language: r.language,
      foilState: r.foilState,
      quantity: r.quantity,
      tradeValuePkn: r.tradeValuePkn,
    }));
    if (!given.length && !received.length) {
      setError('Add cards from your Safe or their offer before completing.');
      return;
    }
    if (!globalThis.confirm?.(`Complete this live trade? Removes ${given.reduce((s, g) => s + g.quantity, 0)} Safe card(s) and adds ${received.reduce((s, r) => s + r.quantity, 0)} received card(s) to your Safe.`)) {
      return;
    }
    setBusy(true);
    setError('');
    try {
      const tok = await getBearer();
      const res = await completeSafeTrade({ given, received }, tok);
      if (Array.isArray(res?.items)) setItems(res.items);
      setMySide([]);
      setTheirSide([]);
      setShareUrl('');
      setMessage(`Trade completed: -${res.givenRemoved || 0} traded out, +${res.receivedAdded || 0} added to Safe.`);
      setMode('binder');
    } catch (err) {
      setError(err?.message || 'Could not complete trade.');
    } finally {
      setBusy(false);
    }
  }

  function TradeSideList(sideProps) {
    return (
      <div class="safe-trade-list">
        <For
          each={sideProps.rows}
          fallback={<p class="muted">{sideProps.emptyText}</p>}
        >
          {(row) => {
            const unit = () => effectiveUnitPkn(row);
            const lineTotal = () => unit() * (Number(row.quantity) || 1);
            return (
              <div class="safe-trade-row">
                <ScanImage class="safe-trade-art" letterClass="safe-trade-art scan-letter" src={cardPicture(row)} label={cardLabel(row)} alt={cardLabel(row)} />
                <div class="safe-trade-row-main">
                  <div class="safe-trade-row-head">
                    <strong>{cardLabel(row)}</strong>
                    <strong>{lineTotal() > 0 ? fmt(lineTotal()) : '—'}</strong>
                  </div>
                  <Show when={setLine(row)}><span class="muted">{setLine(row)}</span></Show>
                  <div class="safe-trade-row-controls">
                    <select
                      aria-label="Condition"
                      value={row.condition}
                      onChange={(e) => patchSideRow(sideProps.side, row.key, { condition: e.currentTarget.value })}
                    >
                      <For each={SAFE_CONDITIONS}>{(c) => <option value={c}>{c}</option>}</For>
                    </select>
                    <select
                      aria-label="Language"
                      value={row.language}
                      onChange={(e) => patchSideRow(sideProps.side, row.key, { language: e.currentTarget.value })}
                    >
                      <For each={SAFE_LANGUAGES}>{(l) => <option value={l}>{l}</option>}</For>
                    </select>
                    <span class="safe-qty-stepper">
                      <button
                        type="button"
                        aria-label="Decrease quantity"
                        onClick={() => {
                          if (row.quantity <= 1) removeSideRow(sideProps.side, row.key);
                          else patchSideRow(sideProps.side, row.key, { quantity: row.quantity - 1 });
                        }}
                      >−</button>
                      <span>{row.quantity}</span>
                      <button
                        type="button"
                        aria-label="Increase quantity"
                        onClick={() => patchSideRow(sideProps.side, row.key, { quantity: Math.min(row.maxQuantity || 99, row.quantity + 1) })}
                      >+</button>
                    </span>
                    <input
                      type="text"
                      inputmode="decimal"
                      class="safe-trade-val-input"
                      aria-label="Custom trade value"
                      placeholder={row.marketPkn > 0 ? priceInputFromPkn(row.marketPkn, currency()) : 'Value'}
                      value={row.tradeValuePkn != null ? priceInputFromPkn(row.tradeValuePkn, currency()) : ''}
                      onChange={(e) => {
                        const raw = e.currentTarget.value.trim();
                        const pkn = raw === '' ? null : pknFromPriceInput(raw, currency());
                        patchSideRow(sideProps.side, row.key, { tradeValuePkn: pkn > 0 ? pkn : null });
                      }}
                    />
                    <span class="muted">{currency()}</span>
                    <button
                      type="button"
                      class="btn ghost"
                      aria-label={`Remove ${cardLabel(row)}`}
                      onClick={() => removeSideRow(sideProps.side, row.key)}
                    >×</button>
                  </div>
                </div>
              </div>
            );
          }}
        </For>
      </div>
    );
  }

  return (
    <div class="safe-desk">
      <Show when={error()}><Alert tone="bad">{error()}</Alert></Show>
      <Show when={message()}><Alert tone="good">{message()}</Alert></Show>

      <div class="safe-mode-bar">
        <div class="pt-tabs" role="tablist" aria-label="Safe views">
          <button
            type="button"
            role="tab"
            aria-selected={String(mode() === 'binder')}
            class={['pt-tab', { on: mode() === 'binder' }]}
            onClick={() => setMode('binder')}
          >
            Trade Safe <b>{safeTotals().cards}</b>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={String(mode() === 'trade')}
            class={['pt-tab', { on: mode() === 'trade' }]}
            onClick={() => setMode('trade')}
          >
            Live Trade Valuator <b>{tradeSummary().myCards + tradeSummary().theirCards}</b>
          </button>
        </div>

        <Show when={mode() === 'binder'}>
          <div class="sd-seg" role="group" aria-label="Safe layout">
            <button type="button" class={['sd-seg-btn', { on: view() === 'grid' }]} onClick={() => chooseView('grid')}>Grid</button>
            <button type="button" class={['sd-seg-btn', { on: view() === 'list' }]} onClick={() => chooseView('list')}>List</button>
            <Show when={view() === 'grid'}>
              <GridZoomControl value={gridZoom()} onChange={(z) => { setGridZoom(z); writeGridZoom('collection', z); }} />
            </Show>
          </div>
        </Show>
      </div>

      <Show when={mode() === 'binder'}>
        <DeskPanel
          title="Your Trade Safe"
          extra={<span class="thread-badge">{safeTotals().cards} · {fmt(safeTotals().totalPkn)}</span>}
        >
          <p class="mypokoin-help">
            Cards kept specifically for live in-person trading and valuing. Separate from your Listings and personal Collection.
            Scan cards directly here with <strong>Add to Safe</strong>, or search below.
          </p>
          <CardQuickSearch placeholder="Quick-add card to Safe (search name, set…)" onPick={onAddToSafe} />

          <div class="collection-tools" style="margin-top: 0.75rem;">
            <input type="search" value={query()} placeholder="Filter Safe cards…" aria-label="Filter Safe cards" onInput={(e) => setQuery(e.currentTarget.value)} />
            <select value={condFilter()} aria-label="Condition" onChange={(e) => setCondFilter(e.currentTarget.value)}>
              <option value="">Condition</option>
              <For each={facets().conditions}>{(c) => <option value={c}>{c}</option>}</For>
            </select>
            <select value={langFilter()} aria-label="Language" onChange={(e) => setLangFilter(e.currentTarget.value)}>
              <option value="">Language</option>
              <For each={facets().languages}>{(l) => <option value={l}>{l}</option>}</For>
            </select>
          </div>

          <Show
            when={!loading()}
            fallback={<p class="muted" style="margin-top: 1rem;">Loading your Safe…</p>}
          >
            <Show
              when={visibleItems().length > 0}
              fallback={(
                <EmptyDesk
                  title="Your Trade Safe is empty"
                  lede="Use Scan & List → Add to Safe, or search above to stage cards for live trading."
                />
              )}
            >
              <div
                class={['collection-grid', { 'is-list': view() === 'list' }]}
                style={view() === 'grid' ? gridZoomStyle(gridZoom()) : undefined}
                ref={morph.ref}
              >
                <For each={visibleItems()}>
                  {(row) => (
                    <article class="collection-tile" data-ownership="safe" data-morph-card="true">
                      <ScanImage class="collection-tile-art" letterClass="collection-tile-art scan-letter" src={cardPicture(row)} label={cardLabel(row)} alt={cardLabel(row)} morphKey={String(row.id ?? '')} />
                      <div class="collection-tile-body" data-morph-text="true">
                        <strong class="thread-title">{cardLabel(row)}</strong>
                        <Show when={setLine(row)}><span class="thread-meta">{setLine(row)}</span></Show>
                        <span class="collection-chips">
                          <span class="facet-chip">Safe</span>
                          <span class="facet-chip">{row.condition}</span>
                          <span class="facet-chip">{row.language}</span>
                          <Show when={row.quantity > 1}><span class="facet-chip">×{row.quantity}</span></Show>
                        </span>
                        <label class="collection-ask">
                          <span>Trade value</span>
                          <span class="collection-ask-input">
                            <input
                              type="text"
                              inputmode="decimal"
                              placeholder={row.marketPkn > 0 ? priceInputFromPkn(row.marketPkn, currency()) : '0.00'}
                              value={row.tradeValuePkn != null ? priceInputFromPkn(row.tradeValuePkn, currency()) : ''}
                              onChange={(e) => onSaveCustomValue(row, e.currentTarget.value)}
                            />
                            <em class="collection-ask-unit">{currency()}</em>
                          </span>
                        </label>
                        <Show when={row.marketPkn > 0}>
                          <span class="thread-meta">Live market: {fmt(row.marketPkn)}</span>
                        </Show>
                        <button
                          type="button"
                          class="btn ghost collection-move"
                          onClick={() => {
                            addRowToMyTrade(row);
                            setMode('trade');
                          }}
                        >
                          + To Live Trade
                        </button>
                      </div>
                      <button
                        type="button"
                        class="thread-remove"
                        aria-label={`Remove ${cardLabel(row)} from Safe`}
                        title="Remove 1 copy from Safe"
                        disabled={busy()}
                        onClick={() => onRemoveSafeItem(row)}
                      >
                        <svg viewBox="0 0 24 24" aria-hidden="true">
                          <path d="M6 6l12 12M18 6L6 18" />
                        </svg>
                      </button>
                    </article>
                  )}
                </For>
              </div>
            </Show>
          </Show>
        </DeskPanel>
      </Show>

      <Show when={mode() === 'trade'}>
        <div class="safe-trade-banner">
          <div class="safe-trade-stat">
            <span>My side ({tradeSummary().myCards} {tradeSummary().myCards === 1 ? 'card' : 'cards'})</span>
            <strong>{fmt(tradeSummary().myPkn)}</strong>
          </div>
          <div class="safe-trade-stat">
            <span>Their side ({tradeSummary().theirCards} {tradeSummary().theirCards === 1 ? 'card' : 'cards'})</span>
            <strong>
              {fmt(tradeSummary().theirEffectivePkn)}
              <Show when={tradePct() < 100}>
                {' '}<small class="muted">({tradePct()}% of {fmt(tradeSummary().theirRawPkn)})</small>
              </Show>
            </strong>
          </div>
          <div
            class={[
              'safe-trade-stat',
              {
                'is-even': tradeSummary().direction === 'even',
                'is-they': tradeSummary().direction === 'they_owe',
                'is-you': tradeSummary().direction === 'you_owe',
              },
            ]}
          >
            <span>Difference</span>
            <strong>
              {tradeSummary().direction === 'even'
                ? 'Even trade'
                : tradeSummary().direction === 'they_owe'
                  ? `They add +${fmt(tradeSummary().absDeltaPkn)}`
                  : `You add +${fmt(tradeSummary().absDeltaPkn)}`}
            </strong>
          </div>
          <div class="safe-trade-stat">
            <span>Trade-in rate</span>
            <div class="safe-pct-row">
              <For each={TRADE_PCT_PRESETS}>
                {(pct) => (
                  <button
                    type="button"
                    class={['safe-pct-pill', { on: tradePct() === pct }]}
                    onClick={() => setTradePct(pct)}
                  >{pct}%</button>
                )}
              </For>
            </div>
          </div>
        </div>

        <div class="safe-trade-actions">
          <div style="display:flex; gap:0.5rem; flex-wrap:wrap;">
            <button
              type="button"
              class="btn"
              disabled={busy() || (!mySide().length && !theirSide().length)}
              onClick={onCompleteTrade}
            >
              Complete trade & update Safe
            </button>
            <button
              type="button"
              class="btn ghost"
              disabled={!mySide().length && !theirSide().length}
              onClick={onShareTrade}
            >
              Share live trade link
            </button>
          </div>
          <button
            type="button"
            class="btn ghost"
            disabled={!mySide().length && !theirSide().length}
            onClick={() => { setMySide([]); setTheirSide([]); setShareUrl(''); }}
          >
            Clear trade
          </button>
        </div>

        <Show when={shareUrl()}>
          <div class="safe-share-box">
            <strong>{copiedShare() ? 'Live trade link copied to clipboard!' : 'Share this live trade valuation:'}</strong>
            <div class="safe-share-url">
              <input type="text" readonly value={shareUrl()} onClick={(e) => e.currentTarget.select()} />
              <button
                type="button"
                class="btn ghost"
                onClick={() => navigator.clipboard?.writeText(shareUrl()).then(() => setCopiedShare(true))}
              >Copy</button>
            </div>
          </div>
        </Show>

        <div class="safe-trade-grid">
          <DeskPanel
            title="My offer"
            extra={<span class="thread-badge">{tradeSummary().myCards} · {fmt(tradeSummary().myPkn)}</span>}
          >
            <Show when={enrichedItems().length > 0}>
              <div style="margin-bottom: 0.65rem;">
                <select
                  aria-label="Add card from your Safe"
                  value=""
                  onChange={(e) => {
                    const id = e.currentTarget.value;
                    if (!id) return;
                    const found = enrichedItems().find((r) => r.id === id);
                    if (found) addRowToMyTrade(found);
                    e.currentTarget.value = '';
                  }}
                >
                  <option value="">+ Pick from your Trade Safe ({enrichedItems().length})…</option>
                  <For each={enrichedItems()}>
                    {(r) => (
                      <option value={r.id}>
                        {cardLabel(r)} ({r.condition} · {r.language}{r.quantity > 1 ? ` ×${r.quantity}` : ''}) — {r.unitPkn > 0 ? fmt(r.unitPkn) : 'unpriced'}
                      </option>
                    )}
                  </For>
                </select>
              </div>
            </Show>
            <CardQuickSearch placeholder="Or search any card to add to My offer…" onPick={(card) => addCardToSide('my', card)} />
            <TradeSideList
              side="my"
              rows={myEnriched()}
              emptyText="Pick cards from your Safe above or search any card."
            />
          </DeskPanel>

          <DeskPanel
            title="Their offer"
            extra={<span class="thread-badge">{tradeSummary().theirCards} · {fmt(tradeSummary().theirEffectivePkn)}</span>}
          >
            <CardQuickSearch placeholder="Search other trader's card (no account needed)…" onPick={(card) => addCardToSide('their', card)} />
            <TradeSideList
              side="their"
              rows={theirEnriched()}
              emptyText="Search cards the other trader is offering to value both sides live."
            />
          </DeskPanel>
        </div>
      </Show>
    </div>
  );
}
