import { createEffect, createMemo, createSignal, For, Show } from 'solid-js';
import { useParams } from '@solidjs/router';
import { useGameNavigate } from '../lib/game-navigate.js';
import { competitiveSectionsToDeckItems } from '../components/decks/deck-format.js';
import { createDeckForGame } from './decks/deck-runtime.js';
import { fetchCheapestPricePknMap, fetchListings } from '@market/api.js';
import { cartItemFromOffer } from '@market/cart-rows.js';
import {
  cardDestinationHref,
  cardImageSrc,
  fetchCompetitiveDecklist,
  FORMAT_LABEL,
  isLimitlessSourceUrl,
  leadersLieDown,
  limitlessUrl,
  placeSuffix,
} from '@market/competitive.js';
import {
  allocateDeckOffers,
  deckRowUnitPrice,
  formatDecklistText,
  normalizeDeckSections,
  summarizeDeck,
} from '@market/decklist-commerce.js';
import { game, gameHref } from '@market/game.js';
import { formatFiatFromPkn, formatLocalFromPkn, formatPkn } from '@market/pkn.js';
import { createViewMorph } from '../lib/view-morph.js';
import CardArt from '../components/CardArt.jsx';
import CopyFeedback from '../components/CopyFeedback.jsx';
import CompetitiveNav, { CompLoading, EmptyDecklistPanel, Flag, NotInSnapshot, PlaceBadge, useAsync } from '../components/CompetitiveNav.jsx';
import { buyerCurrency, buyerFormat } from '../stores/buyer.js';
import { addCartItem } from '../stores/cart.js';

const SECTION_TONES = ['is-pokemon', 'is-trainer', 'is-energy', 'is-extra-a', 'is-extra-b'];

function formatMoney(pkn) {
  const n = Math.round(Number(pkn) || 0);
  if (n <= 0) return '—';
  const formatted = buyerFormat(n);
  if (formatted) return formatted;
  const cur = buyerCurrency() || 'EUR';
  return formatLocalFromPkn(n, cur) || formatPkn(n);
}

function formatShortMoney(pkn) {
  const n = Math.round(Number(pkn) || 0);
  if (n <= 0) return '—';
  const cur = buyerCurrency() || 'EUR';
  if (cur === 'PKN') return formatPkn(n);
  return formatFiatFromPkn(n, cur) || formatPkn(n);
}

/** Split "102.15 DKK (20430 PKN)" into the main amount and bracket PKN line. */
function moneyParts(pkn) {
  const label = formatMoney(pkn);
  const match = String(label).match(/^(.*?)\s*\(([^()]+)\)$/);
  if (match) return { main: match[1], pkn: `(${match[2]})` };
  return { main: label || '—', pkn: '' };
}

function shapedDeckCard(row) {
  const img = cardImageSrc(row);
  return {
    id: String(row.marketplaceCardId || ''),
    name: row.name || 'Card',
    canonicalPath: row.marketplacePath || '',
    imageUrl: img,
    gridImageUrl: img,
    heroImageUrl: img,
  };
}

function pickShowcaseCards(sections, deckName = '') {
  const lying = leadersLieDown(game().id) ? ['leader', 'base'] : [];
  const all = (sections || []).flatMap((s) => s.cards || []).filter((row) => !lying.includes(row.section));
  if (!all.length) return [];
  const needle = String(deckName || '').trim().toLowerCase().split(/\s+/)[0] || '';
  const scored = all
    .map((row, idx) => {
      const lower = String(row.name || '').toLowerCase();
      const nameMatch = needle.length >= 3 && lower.includes(needle) ? 500 : 0;
      const isLeadSec = row.section === 'pokemon' || row.section === 'leader' ? 80 : 0;
      const isEx = /(ex|vstar|vmax|gx|lvl?\.x)/i.test(row.name || '') ? 25 : 0;
      return {
        row,
        score: nameMatch + isLeadSec + isEx + (Number(row.eurPrice) || Number(row.usdPrice) || 0) * 4 + (row.count >= 3 ? 5 : 0) - idx * 0.05,
      };
    })
    .sort((a, b) => b.score - a.score);
  return scored.slice(0, 3).map((x) => x.row);
}

function DeckCardTile(props) {
  const unit = () => deckRowUnitPrice(props.row, props.cheapestMap(), props.directPlans());
  const linePkn = () => (unit().pkn > 0 ? unit().pkn * props.row.count : 0);
  const plan = () => (props.row.marketplaceCardId ? props.directPlans()[props.row.marketplaceCardId] : null);
  const inDirectStock = () => Boolean(plan() && plan().filledQty > 0);
  const stockTitle = () => {
    if (!props.row.marketplaceCardId) return 'Not yet linked to catalog';
    if (inDirectStock()) {
      const p = plan();
      return p.filledQty >= props.row.count
        ? `All ${props.row.count} in direct Pokoin stock`
        : `${p.filledQty}/${props.row.count} in direct Pokoin stock`;
    }
    if (unit().source === 'live') return 'Priced on marketplace (no direct Pokoin cart listing)';
    return 'Market reference estimate';
  };
  const justAdded = () => props.addedKey() === props.row._key;

  return (
    <article class={['deck-card-tile', { 'has-direct-stock': inDirectStock(), 'is-landscape': leadersLieDown(game().id) && ['leader', 'base'].includes(props.row.section) }]} data-morph-card="true">
      <a class="deck-card-art-link" href={gameHref(cardDestinationHref(props.row))}>
        <div class="deck-card-art-wrap">
          <CardArt src={cardImageSrc(props.row)} alt={props.row.name} morphKey={String(props.row._key)} />
          <span class="deck-qty-pill" aria-label={`Quantity ${props.row.count}`}>×{props.row.count}</span>
          <span
            class={[
              'deck-stock-dot',
              inDirectStock() ? 'is-in-stock' : (unit().source === 'live' ? 'is-ref-live' : 'is-ref'),
            ]}
            title={stockTitle()}
          >
            <Show when={inDirectStock()} fallback={unit().source === 'live' ? 'CT' : 'Ref'}>
              {plan().filledQty >= props.row.count ? 'In stock' : `${plan().filledQty}/${props.row.count}`}
            </Show>
          </span>
        </div>
      </a>
      <div class="deck-card-body" data-morph-text="true">
        <a class="deck-card-name" href={gameHref(cardDestinationHref(props.row))} title={props.row.name}>
          {props.row.name}
        </a>
        <div class="deck-card-sub">
          <Show when={props.row.set || props.row.num} fallback={<span>&nbsp;</span>}>
            <span>{[props.row.set, props.row.num].filter(Boolean).join(' ')}</span>
          </Show>
          <Show when={unit().pkn > 0 && props.row.count > 1}>
            <span class="deck-card-each">{formatShortMoney(unit().pkn)} ea</span>
          </Show>
        </div>
        <div class="deck-card-foot">
          <span class={['deck-card-price', { 'is-live': inDirectStock() || unit().source === 'live' }]}>
            {linePkn() > 0 ? formatShortMoney(linePkn()) : '—'}
          </span>
          <Show
            when={inDirectStock()}
            fallback={(
              <a
                class="deck-mini-link"
                href={gameHref(cardDestinationHref(props.row))}
                title="Open card desk"
              >
                View
              </a>
            )}
          >
            <button
              type="button"
              class={['deck-mini-cart', { 'is-done': justAdded() }]}
              onClick={() => props.onAddSingle(props.row)}
              title={`Add ${plan().filledQty}× ${props.row.name} to cart`}
            >
              {justAdded() ? '✓' : '+ Cart'}
            </button>
          </Show>
        </div>
      </div>
    </article>
  );
}

function DeckListRow(props) {
  const unit = () => deckRowUnitPrice(props.row, props.cheapestMap(), props.directPlans());
  const linePkn = () => (unit().pkn > 0 ? unit().pkn * props.row.count : 0);
  const plan = () => (props.row.marketplaceCardId ? props.directPlans()[props.row.marketplaceCardId] : null);
  const inDirectStock = () => Boolean(plan() && plan().filledQty > 0);
  const justAdded = () => props.addedKey() === props.row._key;
  const stockTitle = () => {
    if (!props.row.marketplaceCardId) return 'Not yet linked to catalog';
    if (inDirectStock()) {
      const p = plan();
      return p.filledQty >= props.row.count
        ? `All ${props.row.count} in direct Pokoin stock`
        : `${p.filledQty}/${props.row.count} in direct Pokoin stock`;
    }
    if (unit().source === 'live') return 'Priced on marketplace (no direct Pokoin cart listing)';
    return 'Market reference estimate';
  };
  const extraMarks = () => [props.row.regulation, props.row.type, props.row.supertype].filter(Boolean);

  return (
    <div class={['deck-list-row', { 'has-direct-stock': inDirectStock() }]} data-morph-card="true">
      <a class="deck-list-thumb" href={gameHref(cardDestinationHref(props.row))}>
        <CardArt src={cardImageSrc(props.row)} alt={props.row.name} morphKey={String(props.row._key)} />
      </a>
      <div class="deck-list-main" data-morph-text="true">
        <div class="deck-list-top">
          <span class="deck-list-qty">{props.row.count}×</span>
          <span
            class={[
              'deck-list-mark',
              inDirectStock() ? 'is-in-stock' : (unit().source === 'live' ? 'is-ref-live' : 'is-ref'),
            ]}
            title={stockTitle()}
          >
            <Show when={inDirectStock()} fallback={unit().source === 'live' ? 'CT' : 'Ref'}>
              {plan().filledQty >= props.row.count ? 'In stock' : `${plan().filledQty}/${props.row.count}`}
            </Show>
          </span>
          <For each={extraMarks()}>{(mark) => <span class="deck-list-mark">{mark}</span>}</For>
        </div>
        <a class="deck-list-name" href={gameHref(cardDestinationHref(props.row))} title={props.row.name}>
          {props.row.name}
        </a>
        <Show when={props.row.set || props.row.num}>
          <span class="muted deck-list-set">{[props.row.set, props.row.num].filter(Boolean).join(' ')}</span>
        </Show>
        <div class="deck-list-prices">
          <strong class="deck-list-price">{linePkn() > 0 ? formatShortMoney(linePkn()) : '—'}</strong>
          <Show when={unit().pkn > 0 && props.row.count > 1}>
            <span class="muted deck-list-each">{formatShortMoney(unit().pkn)} ea</span>
          </Show>
        </div>
      </div>
      <div class="deck-list-side">
        <Show
          when={inDirectStock()}
          fallback={(
            <a class="deck-mini-link" href={gameHref(cardDestinationHref(props.row))}>
              {unit().source === 'live' ? 'Offers' : 'View'}
            </a>
          )}
        >
          <button
            type="button"
            class={['deck-mini-cart', { 'is-done': justAdded() }]}
            onClick={() => props.onAddSingle(props.row)}
            title={`Add ${plan().filledQty}× ${props.row.name} to cart`}
          >
            {justAdded() ? '✓' : '+ Cart'}
          </button>
        </Show>
      </div>
    </div>
  );
}

/** /competitive/decklists/:decklistId. */
export default function CompetitiveDecklist() {
  const params = useParams();
  const navigate = useGameNavigate();
  const res = useAsync(() => [game().id, params.decklistId], ([, id]) => fetchCompetitiveDecklist(id));

  const [viewMode, setViewMode] = createSignal('visual'); // 'visual' | 'list'
  const morph = createViewMorph();
  const chooseView = (next) => morph.turn(() => setViewMode(next));
  const [sectionFilter, setSectionFilter] = createSignal('all');
  const [cheapestMap, setCheapestMap] = createSignal({});
  const [directPlans, setDirectPlans] = createSignal({});
  const [stockLoading, setStockLoading] = createSignal(false);
  const [stockChecked, setStockChecked] = createSignal(false);
  const [addingDeck, setAddingDeck] = createSignal(false);
  const [cartBanner, setCartBanner] = createSignal(null);
  const [copied, setCopied] = createSignal(false);
  const [addedKey, setAddedKey] = createSignal('');

  const sections = createMemo(() => normalizeDeckSections(res.data()));
  const allRows = createMemo(() => sections().flatMap((s) => s.cards));
  const showcase = createMemo(() => pickShowcaseCards(sections(), res.data()?.decklist?.deckName));
  const summary = createMemo(() => summarizeDeck(sections(), cheapestMap(), directPlans(), res.data()?.decklist));

  const visibleSections = createMemo(() => {
    const filter = sectionFilter();
    if (filter === 'all') return sections();
    return sections().filter((sec) => sec.key === filter);
  });

  createEffect(() => res.data()?.decklist?.deckName, (name) => {
    document.title = `${name || 'Decklist'} · Pokoin`;
  });

  // Load live Pokoin prices + direct cart availability whenever the decklist changes.
  createEffect(
    () => [res.data()?.decklist?.id, allRows().length],
    ([deckId]) => {
      const rows = allRows();
      setCheapestMap({});
      setDirectPlans({});
      setStockChecked(false);
      setCartBanner(null);
      setSectionFilter('all');
      if (!deckId || !rows.length) return undefined;

      let cancelled = false;
      const linkedRows = rows.filter((r) => r.marketplaceCardId);
      const uniqueIds = [...new Set(linkedRows.map((r) => r.marketplaceCardId))];

      // 1. Fast batch cheapest price check (single call up to 50 IDs).
      if (uniqueIds.length) {
        fetchCheapestPricePknMap(uniqueIds).then((map) => {
          if (!cancelled && map) setCheapestMap(map);
        }).catch(() => {});
      }

      // 2. Live cart-addable listing scan (capped concurrency 6) for exact deck quantities.
      if (linkedRows.length) {
        setStockLoading(true);
        (async () => {
          const needById = new Map();
          for (const r of linkedRows) {
            needById.set(r.marketplaceCardId, (needById.get(r.marketplaceCardId) || 0) + r.count);
          }
          const queue = [...needById.entries()];
          const plans = {};
          let cursor = 0;

          async function worker() {
            while (cursor < queue.length && !cancelled) {
              const [cardId, needQty] = queue[cursor];
              cursor += 1;
              const listed = await fetchListings(cardId, { limit: 60 }).catch(() => null);
              if (cancelled) return;
              plans[cardId] = allocateDeckOffers(needQty, listed?.listings || []);
            }
          }

          await Promise.all(Array.from({ length: Math.min(6, queue.length) }, () => worker()));
          if (!cancelled) {
            setDirectPlans(plans);
            setStockChecked(true);
            setStockLoading(false);
          }
        })();
      } else {
        setStockChecked(true);
        setStockLoading(false);
      }

      return () => { cancelled = true; };
    },
  );

  function addSingleCard(row) {
    const plan = row.marketplaceCardId ? directPlans()[row.marketplaceCardId] : null;
    if (!plan || !plan.allocations.length) return;
    const shaped = shapedDeckCard(row);
    for (const alloc of plan.allocations) {
      addCartItem({ ...cartItemFromOffer(shaped, alloc.offer), qty: alloc.qty });
    }
    setAddedKey(row._key);
    setTimeout(() => {
      if (addedKey() === row._key) setAddedKey('');
    }, 1800);
    setCartBanner({
      tone: 'ok',
      text: `Added ${plan.filledQty}× ${row.name} to your cart (${formatMoney(plan.subtotalPkn)}).`,
      showCartLink: true,
    });
  }

  async function addWholeDeckToCart() {
    if (addingDeck()) return;
    setAddingDeck(true);
    try {
      let plans = directPlans();
      const rows = allRows();
      const linkedRows = rows.filter((r) => r.marketplaceCardId);

      // If the user clicked before the background scan finished, resolve now.
      if (!stockChecked() && linkedRows.length) {
        const needById = new Map();
        for (const r of linkedRows) {
          needById.set(r.marketplaceCardId, (needById.get(r.marketplaceCardId) || 0) + r.count);
        }
        const queue = [...needById.entries()];
        const resolved = {};
        let cursor = 0;
        async function worker() {
          while (cursor < queue.length) {
            const [cardId, needQty] = queue[cursor];
            cursor += 1;
            const listed = await fetchListings(cardId, { limit: 60 }).catch(() => null);
            resolved[cardId] = allocateDeckOffers(needQty, listed?.listings || []);
          }
        }
        await Promise.all(Array.from({ length: Math.min(6, queue.length) }, () => worker()));
        plans = resolved;
        setDirectPlans(resolved);
        setStockChecked(true);
        setStockLoading(false);
      }

      const itemsToAdd = [];
      let addedCopies = 0;
      let addedUnique = 0;
      let totalPkn = 0;
      const seenCardIds = new Set();

      for (const row of linkedRows) {
        if (seenCardIds.has(row.marketplaceCardId)) continue;
        seenCardIds.add(row.marketplaceCardId);
        const plan = plans[row.marketplaceCardId];
        if (!plan || !plan.allocations.length) continue;
        const shaped = shapedDeckCard(row);
        addedUnique += 1;
        for (const alloc of plan.allocations) {
          itemsToAdd.push({ ...cartItemFromOffer(shaped, alloc.offer), qty: alloc.qty });
          addedCopies += alloc.qty;
          totalPkn += alloc.unitPkn * alloc.qty;
        }
      }

      for (const item of itemsToAdd) addCartItem(item);

      const totalCopies = summary().totalCopies;
      const missing = Math.max(0, totalCopies - addedCopies);
      if (addedCopies > 0) {
        setCartBanner({
          tone: 'ok',
          text: `Added ${addedCopies} of ${totalCopies} cards (${addedUnique} unique · ${formatMoney(totalPkn)}) to your cart.${missing > 0 ? ` ${missing} copies currently have no direct Pokoin seller listings.` : ''}`,
          showCartLink: true,
        });
      } else {
        setCartBanner({
          tone: 'info',
          text: 'No direct Pokoin seller listings are in stock for this list right now. Open any card to place a Buy Offer, or sell this list if you own it!',
          showCartLink: false,
          showSellLink: true,
        });
      }
    } finally {
      setAddingDeck(false);
    }
  }

  async function copyDeckText() {
    const text = formatDecklistText(sections());
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch (_) {
      // ignore clipboard permission denial
    }
  }

  function editAsMyDeck() {
    const meta = res.data()?.decklist;
    const gameId = game().id || 'pokemon';
    const items = competitiveSectionsToDeckItems(sections(), gameId);
    const created = createDeckForGame(gameId, {
      name: meta?.deckName || (meta?.player ? `${meta.player}'s deck` : 'Decklist'),
      format: meta?.format || '',
      items,
    });
    navigate(`/mypokoin/decks/${created.id}`);
  }

  function sectionSubtotalPkn(sec) {
    return (sec.cards || []).reduce((sum, row) => {
      const unit = deckRowUnitPrice(row, cheapestMap(), directPlans());
      return sum + (unit.pkn > 0 ? unit.pkn * row.count : 0);
    }, 0);
  }

  return (
    <Show when={!res.loading()} fallback={<div class="page desk comp-page"><CompetitiveNav /><CompLoading /></div>}>
      <Show when={res.data()} fallback={<NotInSnapshot>That decklist was not found.</NotInSnapshot>}>
        {(payload) => {
          const list = () => payload().decklist;
          const hasCards = () => allRows().length > 0;
          const archetypeHref = () => (list().deck ? gameHref(`/competitive/decks/${list().deck}`) : '');
          const limitlessHref = () => limitlessUrl(list().sourceUrl, game().id);
          const sellHref = () => gameHref(`/competitive/decklists/${list().id}/sell`);
          const deckPrice = () => {
            if (summary().fullDeckPkn > 0) return moneyParts(summary().fullDeckPkn);
            if (summary().priceEur > 0) return { main: `€${summary().priceEur.toFixed(2)}`, pkn: '' };
            return { main: '—', pkn: '' };
          };
          const addBtnLabel = () => {
            if (addingDeck()) return 'Adding deck to cart…';
            if (stockChecked()) {
              const ready = summary().cartReadyCopies;
              const total = summary().totalCopies;
              if (ready > 0) {
                return `Add ${ready}/${total} to cart · ${formatShortMoney(summary().cartSubtotalPkn)}`;
              }
              return 'Add whole deck to cart';
            }
            return 'Add whole deck to cart';
          };

          return (
            <div class="page desk comp-page deck-page" ref={morph.ref}>
              <CompetitiveNav />

              <section class="deck-hero">
                <div class="deck-hero-fan" aria-hidden="true">
                  <For each={hasCards() ? showcase().map(cardImageSrc) : (list().fan || [])}>
                    {(picture, idx) => (
                      <div class={`deck-fan-card is-pos-${idx()}`}>
                        <CardArt src={picture} alt="" />
                      </div>
                    )}
                  </For>
                </div>

                <div class="deck-hero-info">
                  <div class="deck-hero-eyebrow">
                    <Show when={list().place}>
                      <PlaceBadge place={list().place} label={`${list().place}${placeSuffix(list().place)} Place`} />
                    </Show>
                    <Show when={list().format}>
                      <span class="deck-meta-pill">{FORMAT_LABEL[list().format] || list().format}</span>
                    </Show>
                    <Show when={hasCards()}>
                      <span class="deck-meta-pill">{summary().totalCopies} cards · {summary().uniqueCards} unique</span>
                    </Show>
                  </div>

                  <h2 class="deck-hero-title">
                    <Show when={list().deck} fallback={list().deckName || (list().player ? `${list().player}'s deck` : 'Decklist')}>
                      <a href={archetypeHref()}>{list().deckName || 'Deck'}</a>
                    </Show>
                  </h2>

                  <p class="deck-hero-meta muted">
                    <span class="deck-meta-fact">
                      <Flag cc={list().flag} />
                      <Show
                        when={list().playerId && !String(list().playerId).startsWith('jp-')}
                        fallback={<strong class="comp-player-bold">{list().player || 'Player'}</strong>}
                      >
                        <a class="comp-player-bold" href={gameHref(`/competitive/players/${list().playerId}`)}>
                          {list().player}
                        </a>
                      </Show>
                    </span>
                    <Show when={list().event}>
                      <span class="deck-meta-fact">
                        <a href={gameHref(`/competitive/tournaments/${list().event}`)}>
                          {list().eventName || list().event}
                        </a>
                      </span>
                    </Show>
                    <Show when={list().date}>
                      <span class="deck-meta-fact">{list().date}</span>
                    </Show>
                    <Show when={isLimitlessSourceUrl(list().sourceUrl)}>
                      <span class="deck-meta-fact">
                        <a class="deck-source-link" href={String(list().sourceUrl).trim()} target="_blank" rel="noopener noreferrer">
                          Limitless ↗
                        </a>
                      </span>
                    </Show>
                  </p>
                </div>

                <Show when={hasCards()}>
                  <div class="deck-hero-commerce">
                  <div class="deck-price-box">
                    <div class="deck-price-head">
                      <span class="deck-price-kicker">Full deck price</span>
                    </div>
                    <strong class="deck-price-main">
                      <span class="deck-price-amount">{deckPrice().main}</span>
                      <Show when={deckPrice().pkn}>
                        <span class="deck-price-pkn">{deckPrice().pkn}</span>
                      </Show>
                    </strong>
                    <div class="deck-price-sub muted">
                      <Show when={summary().priceUsd > 0 || summary().priceEur > 0}>
                        <span>
                          Ref:
                          {summary().priceUsd > 0 ? ` $${summary().priceUsd.toFixed(2)}` : ''}
                          {summary().priceUsd > 0 && summary().priceEur > 0 ? ' · ' : ' '}
                          {summary().priceEur > 0 ? `€${summary().priceEur.toFixed(2)}` : ''}
                        </span>
                      </Show>
                    </div>
                    <div class="deck-stock-summary">
                      <Show
                        when={!stockLoading()}
                        fallback={<span class="deck-stock-pill is-checking">Checking live Pokoin stock…</span>}
                      >
                        <Show
                          when={summary().cartReadyCopies > 0}
                          fallback={(
                            <span class="deck-stock-pill is-low">
                              {summary().livePricedCopies > 0
                                ? `${summary().livePricedCopies}/${summary().totalCopies} priced · 0 direct Pokoin stock`
                                : '0 direct Pokoin stock right now'}
                            </span>
                          )}
                        >
                          <span class="deck-stock-pill is-ready">
                            {summary().cartReadyCopies}/{summary().totalCopies} ready for Pokoin cart
                          </span>
                        </Show>
                      </Show>
                    </div>
                  </div>

                  <div class="deck-cta-stack">
                    <button
                      type="button"
                      class="btn deck-btn-cart"
                      disabled={addingDeck()}
                      onClick={addWholeDeckToCart}
                    >
                      {addBtnLabel()}
                    </button>
                    <div class="deck-cta-row">
                      <button type="button" class="btn ghost deck-btn-edit" onClick={editAsMyDeck}>
                        Edit as my deck
                      </button>
                      <a class="btn ghost deck-btn-sell" href={sellHref()}>
                        Sell this list
                      </a>
                      <button type="button" class="btn ghost deck-btn-copy ui-copy-btn" data-done={copied() ? '' : undefined} onClick={copyDeckText}>
                        <CopyFeedback copied={copied()} label="Copy list" doneLabel="Copied" />
                      </button>
                    </div>
                  </div>
                  </div>
                </Show>
                <Show when={!hasCards()}>
                  <EmptyDecklistPanel
                    archetypeHref={archetypeHref()}
                    archetypeLabel={list().deckName}
                    limitlessHref={limitlessHref()}
                  />
                </Show>
              </section>


              <Show when={cartBanner()}>
                {(b) => (
                  <div class={['deck-action-banner', b().tone === 'ok' ? 'is-ok' : 'is-info']} role="status">
                    <span>{b().text}</span>
                    <div class="deck-banner-links">
                      <Show when={b().showCartLink}>
                        <a class="deck-banner-cta" href="/cart">View cart →</a>
                      </Show>
                      <Show when={b().showSellLink}>
                        <a class="deck-banner-cta" href={sellHref()}>Sell this list →</a>
                      </Show>
                    </div>
                  </div>
                )}
              </Show>

              <Show when={hasCards()}>
              <div class="deck-toolbar">
                <div class="deck-comp-bar-wrap">
                  <div class="deck-comp-bar" aria-label="Deck composition">
                    <For each={sections()}>
                      {(sec, idx) => (
                        <span
                          class={`deck-comp-seg ${SECTION_TONES[idx() % SECTION_TONES.length]}`}
                          style={{ flex: String(sec.count) }}
                          title={`${sec.label}: ${sec.count}`}
                        />
                      )}
                    </For>
                  </div>
                  <div class="deck-filter-pills" role="tablist" aria-label="Filter deck section">
                    <button
                      type="button"
                      class={['deck-pill', { on: sectionFilter() === 'all' }]}
                      onClick={() => setSectionFilter('all')}
                    >
                      All ({summary().totalCopies})
                    </button>
                    <For each={sections()}>
                      {(sec, idx) => (
                        <button
                          type="button"
                          class={['deck-pill', { on: sectionFilter() === sec.key }]}
                          onClick={() => setSectionFilter(sec.key)}
                        >
                          <i class={`deck-dot ${SECTION_TONES[idx() % SECTION_TONES.length]}`} />
                          {sec.label} ({sec.count})
                        </button>
                      )}
                    </For>
                  </div>
                </div>

                <div class="deck-view-switch" role="group" aria-label="Decklist view">
                  <button
                    type="button"
                    class={['deck-view-btn', { on: viewMode() === 'visual' }]}
                    onClick={() => chooseView('visual')}
                  >
                    Visual Grid
                  </button>
                  <button
                    type="button"
                    class={['deck-view-btn', { on: viewMode() === 'list' }]}
                    onClick={() => chooseView('list')}
                  >
                    List
                  </button>
                </div>
              </div>

              <div class="deck-sections-stack">
                <For each={visibleSections()}>
                  {(sec) => (
                    <section class="deck-section">
                      <header class="deck-section-head">
                        <h3>
                          {sec.label}
                          <span class="deck-section-count">{sec.count}</span>
                        </h3>
                        <Show when={sectionSubtotalPkn(sec) > 0}>
                          <span class="deck-section-total muted">
                            {formatMoney(sectionSubtotalPkn(sec))}
                          </span>
                        </Show>
                      </header>

                      <Show
                        when={viewMode() === 'visual'}
                        fallback={(
                          <div class="deck-list-grid">
                            <For each={sec.cards}>
                              {(row) => (
                                <DeckListRow
                                  row={row}
                                  cheapestMap={cheapestMap}
                                  directPlans={directPlans}
                                  addedKey={addedKey}
                                  onAddSingle={addSingleCard}
                                />
                              )}
                            </For>
                          </div>
                        )}
                      >
                        <div class="deck-visual-grid">
                          <For each={sec.cards}>
                            {(row) => (
                              <DeckCardTile
                                row={row}
                                cheapestMap={cheapestMap}
                                directPlans={directPlans}
                                addedKey={addedKey}
                                onAddSingle={addSingleCard}
                              />
                            )}
                          </For>
                        </div>
                      </Show>
                    </section>
                  )}
                </For>
              </div>
              </Show>
            </div>
          );
        }}
      </Show>
    </Show>
  );
}
