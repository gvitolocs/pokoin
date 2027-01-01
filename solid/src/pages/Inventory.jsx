import { createEffect, createMemo, createSignal, For, Match, Show, Switch, untrack } from 'solid-js';
import { useLocation, useSearchParams } from '@solidjs/router';
import { exportStockCsv, fetchSellerBoxSlots } from '@market/api.js';
import {
  extractBoxExtraGames,
  listingBox,
  mergeBoxRows,
  summarizeLiveInventory,
} from '@market/inventory-listings.js';
import { applyBulkEditedRows, applyEditedRow, removeListingRow } from '@market/listing-row-edit.js';
import { game } from '@market/game.js';
import { hasStoredBooks, inventoryBooks, readCachedPricerSettings, writeCachedPricerSettings } from '@market/inventory-book.js';
import { formatSellerPrice } from '@market/seller-currency.js';
import '@market/export-preview.css';
import { Alert, DeskPanel, EmptyDesk, SkeletonThreads } from '../components/Desk.jsx';
import CollectionHoldings from '../components/inventory/CollectionHoldings.jsx';
import CollectionTabs from '../components/decks/CollectionTabs.jsx';
import DeckCountProbe from '../components/decks/DeckCountProbe.jsx';
import { MyDecksPanel } from './decks/MyDecks.jsx';
import { isDeckPreview } from './decks/deck-runtime.js';
import SafeHoldings from '../components/inventory/SafeHoldings.jsx';
import InventoryBoard from '../components/inventory/InventoryBoard.jsx';
import LocationBoard from '../components/inventory/LocationBoard.jsx';
import PricerDefaults from '../components/inventory/PricerDefaults.jsx';
import PricerTab from '../components/pricer/PricerTab.jsx';
import { SilverPricingGate } from '../components/pricer/PricerProgressBar.jsx';
import { createPricing } from '../components/pricer/pricing-store.js';
import WipeAllInventory from '../components/profile/WipeAllInventory.jsx';
import SignedIn from '../components/SignedIn.jsx';
import StockNav from '../components/StockNav.jsx';
import {
  allowMypokoinPreview,
  MYPOKOIN_PREVIEW_BANNER,
  previewListings,
  previewPricer,
  previewComps,
  previewGroups,
  previewStrategies,
} from './mypokoin-preview.js';
import { loadOwnerBook } from '../lib/owner-book.js';
import { accountProfile, accountSilver } from '../stores/account.js';
import { authUid, getBearer, signedIn } from '../stores/auth.js';
import { sellerCurrency } from '../stores/buyer.js';

const FORMATS = [
  { id: 'powertools', label: 'Power Tools' },
  { id: 'cardmarket', label: 'Cardmarket' },
  { id: 'cardtrader', label: 'CardTrader' },
  { id: 'tcgplayer', label: 'TCGPlayer' },
];

const LISTING_METRICS = ['Live listings', 'Cards in stock', 'Total asking', 'Paused'];

function downloadBlob(blob, filename) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.click();
  URL.revokeObjectURL(url);
}

/** First rows of an export file, including quoted commas and line breaks. */
function parseCsvPreview(text, limit = 8) {
  const rows = [];
  let row = [];
  let cell = '';
  let quotes = false;
  const src = String(text || '').replace(/^﻿/, '');
  for (let i = 0; i < src.length; i += 1) {
    const ch = src[i];
    if (quotes) {
      if (ch === '"') {
        if (src[i + 1] === '"') {
          cell += '"';
          i += 1;
        } else quotes = false;
      } else cell += ch;
    } else if (ch === '"') quotes = true;
    else if (ch === ',') {
      row.push(cell);
      cell = '';
    } else if (ch === '\n' || ch === '\r') {
      if (ch === '\r' && src[i + 1] === '\n') i += 1;
      row.push(cell);
      cell = '';
      if (row.some((value) => value !== '')) rows.push(row);
      row = [];
      if (rows.length > limit) break;
    } else cell += ch;
  }
  if ((cell || row.length) && rows.length <= limit) {
    row.push(cell);
    if (row.some((value) => value !== '')) rows.push(row);
  }
  const [headers, ...body] = rows;
  return { headers: headers || [], rows: body.slice(0, limit) };
}

/** The tab and storage box the path names (React useMatch on each route). */
function tabOf(pathname) {
  const path = String(pathname || '').replace(/\/+$/, '');
  const boxMatch = /^\/mypokoin\/location\/([^/]+)/.exec(path);
  let locationName = '';
  if (boxMatch) {
    try { locationName = decodeURIComponent(boxMatch[1]); } catch (_) { locationName = boxMatch[1]; }
    // The auth bounce can double-encode the · separator — decode once more.
    if (locationName.includes('%')) {
      try { locationName = decodeURIComponent(locationName); } catch (_) { /* keep */ }
    }
  }
  return {
    importTab: path === '/mypokoin/import',
    settingsTab: path === '/mypokoin/settings',
    pricerTab: path === '/mypokoin/pricer',
    collectionTab: path === '/mypokoin/collection',
    decksTab: path === '/mypokoin/collection/decks',
    safeTab: path === '/mypokoin/safe',
    locationName,
  };
}

function InventoryDesk(props) {
  const location = useLocation();
  const tab = createMemo(() => tabOf(location.pathname), {
    equals: (a, b) => a.importTab === b.importTab && a.settingsTab === b.settingsTab && a.pricerTab === b.pricerTab
      && a.collectionTab === b.collectionTab && a.decksTab === b.decksTab && a.safeTab === b.safeTab && a.locationName === b.locationName,
  });
  // Sellers read their prices in local currency; the market column of the
  // board prints in the same unit as the Price cell beside it.
  const formatPrice = (pkn) => formatSellerPrice(pkn, sellerCurrency());
  const [rows, setRows] = createSignal(props.preview ? previewListings() : null);
  // A first load paints page by page; its totals wait for the whole book.
  const [partial, setPartial] = createSignal(false);
  // A stored book answers from IndexedDB in a few ms: no skeleton flash before it.
  const [waitShown, setWaitShown] = createSignal(Boolean(props.preview) || !hasStoredBooks());
  if (!waitShown()) setTimeout(() => setWaitShown(true), 300);
  const [error, setError] = createSignal('');
  const [previewFormat, setPreviewFormat] = createSignal('powertools');
  const [preview, setPreview] = createSignal(null);
  const [previewBlob, setPreviewBlob] = createSignal(null);
  const [busy, setBusy] = createSignal('');
  const [collectionStats, setCollectionStats] = createSignal(null);
  const [decksCount, setDecksCount] = createSignal(undefined);
  const [safeStats, setSafeStats] = createSignal(null);
  // Cross-game rows for the active physical box (`/mypokoin/location/<box>`),
  // keyed by extra game slug (everything besides `selectedGame`).
  const [boxExtraByGame, setBoxExtraByGame] = createSignal({});
  const [boxExtraLoading, setBoxExtraLoading] = createSignal(false);
  // Unified owner book across all 24 TCGs so MyPokoin Inventory shows every
  // listed game together and filters client-side by TCG.
  const selectedGame = 'all';
  let paintedKey = '';

  // One identity for the listings load: the cached session uid and the
  // restored Firebase uid are the same seller, so their arrival in either
  // order must not cancel a request already in flight.
  const listingsUid = createMemo(() => (signedIn() ? authUid() || accountProfile()?.uid || '' : ''));
  // The seller's last pricer settings paint the market column with the book.
  const [pricerDefaults, setPricerDefaults] = createSignal(
    props.preview ? previewPricer() : readCachedPricerSettings(untrack(listingsUid)),
  );

  // Strategies, pricing groups and memberships: one source for the board and the Pricer tab.
  const pricing = createPricing(props.preview
    ? {
      preview: true,
      previewState: { strategies: previewStrategies(), groups: previewGroups().groups, pairs: previewGroups().memberships },
      previewComps: previewComps(),
      pricerSettings: previewPricer(),
      rows,
      setRows: (next) => setRows(() => next),
    }
    : {});

  function readBook(uid, onUpdate, force = false) {
    return loadOwnerBook(uid, selectedGame, onUpdate, { force });
  }

  async function reload() {
    const uid = listingsUid();
    if (!uid) return;
    inventoryBooks.invalidate(uid, selectedGame);
    return readBook(uid, (next, complete = true) => {
      if (listingsUid() !== uid) return;
      setPartial(!complete);
      setRows(next);
    }, true);
  }

  // A row's edit or unlist is already on the server: paint the new book and keep
  // the memory copy in step, so another tab of the desk does not show the old row.
  function paintRows(next) {
    setRows(next);
    const book = inventoryBooks.peek(listingsUid(), selectedGame);
    if (book) book.rows = next;
  }

  createEffect(
    () => ({ uid: listingsUid(), ...tab() }),
    ({ uid, importTab, settingsTab, pricerTab, collectionTab, decksTab, locationName }) => {
      document.title = decksTab
        ? 'My decks · MyPokoin'
        : collectionTab
        ? 'Collection · MyPokoin'
        : settingsTab
        ? 'Settings · MyPokoin'
        : pricerTab
        ? 'Pricer · MyPokoin'
        : locationName
        ? `${locationName} · MyPokoin`
        : (importTab ? 'Export · MyPokoin' : 'MyPokoin · Pokoin');
      // The Collection tabs load holdings or decks, not listings.
      if (props.preview) return undefined;
      if (!uid || collectionTab || decksTab) return undefined;
      let cancelled = false;
      const key = `${uid}:${selectedGame}`;
      if (paintedKey !== key) {
        paintedKey = key;
        // Another seller's rows never stay on screen; this seller's book
        // paints now (memory) or as soon as IndexedDB answers.
        setRows(inventoryBooks.peek(uid, selectedGame)?.rows ?? null);
      }
      readBook(uid, (next, complete = true) => {
        if (cancelled) return;
        setError('');
        setPartial(!complete);
        setRows(next);
      }).catch((err) => {
        if (!cancelled) setError(err.message || 'Listings failed.');
      });
      return () => { cancelled = true; };
    },
  );

  // Pricer defaults feed the board's market column and source preselect.
  createEffect(
    () => (!tab().importTab && !tab().collectionTab && !tab().decksTab ? listingsUid() : ''),
    (uid) => {
      if (props.preview || !uid) return undefined;
      let cancelled = false;
      pricing.refresh()
        .then((data) => {
          if (cancelled || !data) return;
          const settings = data.pricerSettings || {};
          writeCachedPricerSettings(uid, settings);
          setPricerDefaults(() => settings);
        })
        .catch(() => {});
      return () => { cancelled = true; };
    },
  );

  createEffect(
    () => (signedIn() && tab().importTab ? previewFormat() : ''),
    (format) => {
      if (!format) return undefined;
      let cancelled = false;
      setBusy(format);
      setError('');
      getBearer()
        .then((token) => exportStockCsv(format, token))
        .then(async (blob) => {
          if (cancelled) return;
          const text = await blob.text();
          if (cancelled) return;
          setPreview(parseCsvPreview(text));
          setPreviewBlob(() => blob);
        })
        .catch((err) => {
          if (!cancelled) {
            setPreview(null);
            setPreviewBlob(null);
            setError(err.message || 'Export preview failed.');
          }
        })
        .finally(() => {
          if (!cancelled) setBusy('');
        });
      return () => { cancelled = true; };
    },
  );

  function onDownload() {
    if (!previewBlob()) return;
    downloadBlob(previewBlob(), `pokoin-stock-${previewFormat()}.csv`);
  }

  // When viewing a physical storage box (`/mypokoin/location/<box>`), ask
  // `box-slots` which other TCGs also live in that box and load their owner
  // books so mixed-TCG boxes (e.g. Pokémon pos 23 + Magic pos 24) show together.
  createEffect(
    () => ({ uid: listingsUid(), box: listingBox(tab().locationName) }),
    ({ uid, box }) => {
      setBoxExtraByGame({});
      setBoxExtraLoading(false);
      if (props.preview || !uid || !box || selectedGame === 'all') return undefined;
      let cancelled = false;
      setBoxExtraLoading(true);
      (async () => {
        try {
          const token = await getBearer();
          if (cancelled || !token) return;
          const data = await fetchSellerBoxSlots(uid, token, { box });
          if (cancelled) return;
          const extras = extractBoxExtraGames(data?.rows, selectedGame);
          if (!extras.length) return;
          await Promise.all(extras.map((extraGame) => loadOwnerBook(uid, extraGame, (next) => {
            if (cancelled) return;
            setBoxExtraByGame((prev) => ({ ...prev, [extraGame]: next }));
          }).catch(() => {})));
        } catch (_) {
          // Primary game's box view still renders cleanly if box-slots fails.
        } finally {
          if (!cancelled) setBoxExtraLoading(false);
        }
      })();
      return () => { cancelled = true; };
    },
  );

  const onListings = () => !tab().importTab && !tab().settingsTab && !tab().pricerTab && !tab().collectionTab && !tab().decksTab && !tab().safeTab;
  const locationName = () => tab().locationName;
  const boxRows = createMemo(() => {
    const loc = locationName();
    if (!loc) return [];
    return mergeBoxRows(rows() || [], boxExtraByGame(), loc, selectedGame);
  });
  const metrics = () => {
    if (tab().collectionTab) {
      const stats = collectionStats();
      if (!stats) return [];
      return [
        { value: stats.owned, label: 'Cards owned' },
        { value: stats.held, label: 'Held back' },
        { value: stats.listed, label: 'Listed' },
      ];
    }
    if (tab().safeTab) {
      const stats = safeStats();
      if (!stats) return [];
      return [
        { value: stats.cards, label: 'Safe cards' },
        { value: formatPrice(stats.valuePkn), label: 'Live value' },
        { value: stats.inTrade, label: 'In trade' },
      ];
    }
    const live = rows();
    if (!onListings()) return [];
    // Hold the tiles' row while the first book loads, so it does not push the page.
    if (!live || partial()) return LISTING_METRICS.map((label) => ({ value: '—', label }));
    const scoped = locationName() ? boxRows() : live;
    const summary = summarizeLiveInventory(scoped);
    const paused = scoped.filter((row) => String(row.status || '').toLowerCase() === 'paused').length;
    return [
      { value: summary.listings, label: LISTING_METRICS[0] },
      { value: summary.cards, label: LISTING_METRICS[1] },
      { value: formatPrice(summary.listedPkn), label: LISTING_METRICS[2] },
      { value: paused, label: LISTING_METRICS[3] },
    ];
  };

  return (
    <div class="page desk mypokoin">
      <Show when={props.preview}>
        <p class="seller-preview-banner" role="status">{MYPOKOIN_PREVIEW_BANNER}</p>
      </Show>
      <StockNav
        title={locationName() ? locationName() : (onListings() ? 'Listings' : undefined)}
        lede={onListings() ? 'Manage stock, compare prices, and reprice.' : 'Live listings, the cards you hold, and what you export.'}
        metrics={metrics()}
        forceActive={locationName() ? 'Listings' : ''}
      >
        <a class="btn inv-list-btn" href="/inventory/scan">
          <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M14.5 4h-5L7.5 7H4a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V9a2 2 0 0 0-2-2h-3.5l-2-3z" />
            <circle cx="12" cy="13" r="3.5" />
          </svg>
          <span>List</span>
        </a>
      </StockNav>
      <Alert>{error()}</Alert>

      <Show when={tab().importTab}>
        <DeskPanel title="Export stock">
          <p class="mypokoin-help">Download the live book as CSV. The table below is the file you will save.</p>
          <div class="stock-csv-bar" role="group" aria-label="Export format">
            <For each={FORMATS}>
              {(row) => (
                <button
                  type="button"
                  class={row.id === previewFormat() ? 'btn' : 'btn ghost'}
                  aria-pressed={String(row.id === previewFormat())}
                  disabled={Boolean(busy()) && row.id !== previewFormat()}
                  onClick={() => setPreviewFormat(row.id)}
                >
                  {busy() === row.id ? 'Loading…' : row.label}
                </button>
              )}
            </For>
            <button type="button" class="btn ghost" onClick={onDownload} disabled={!previewBlob() || Boolean(busy())}>
              Download CSV
            </button>
            <a class="btn ghost" href="/mypokoin/spreadsheet">Import in spreadsheet</a>
          </div>
          <Show when={preview()} fallback={<Show when={busy()}><p class="muted">Loading preview…</p></Show>}>
            {(data) => (
              <div class="export-preview-wrap">
                <p class="export-preview-note">
                  {data().rows.length
                    ? `First ${data().rows.length} ${data().rows.length === 1 ? 'row' : 'rows'} of the ${FORMATS.find((row) => row.id === previewFormat())?.label || ''} file.`
                    : 'No listings to export.'}
                </p>
                <table class="export-preview">
                  <thead>
                    <tr>
                      <For each={data().headers}>{(header) => <th>{header}</th>}</For>
                    </tr>
                  </thead>
                  <tbody>
                    <For
                      each={data().rows}
                      fallback={<tr><td colSpan={Math.max(data().headers.length, 1)}>No listings to export.</td></tr>}
                    >
                      {(cells) => (
                        <tr>
                          <For each={data().headers}>{(_header, cellIndex) => <td>{cells[cellIndex()] || ''}</td>}</For>
                        </tr>
                      )}
                    </For>
                  </tbody>
                </table>
              </div>
            )}
          </Show>
        </DeskPanel>
      </Show>

      <Show when={tab().collectionTab || tab().decksTab}>
        <CollectionTabs
          active={tab().decksTab ? 'decks' : 'cards'}
          cardsCount={collectionStats()?.owned}
          decksCount={decksCount()}
          search={isDeckPreview(location.search) ? location.search : ''}
        />
      </Show>
      <Show when={tab().collectionTab}>
        <div id="collection-panel-cards" role="tabpanel" aria-labelledby="collection-tab-cards">
          <DeckCountProbe preview={isDeckPreview(location.search)} onCount={setDecksCount} />
          <CollectionHoldings preview={props.preview} onStats={setCollectionStats} />
        </div>
      </Show>
      <Show when={tab().decksTab}>
        <MyDecksPanel preview={isDeckPreview(location.search)} onCount={setDecksCount} />
      </Show>
      <Show when={tab().safeTab}><SafeHoldings preview={props.preview} onStats={setSafeStats} /></Show>

      <Show when={onListings() && rows() == null && !error()}>
        {/* First visit only (later visits paint the stored book): holds the
            footer below the fold so the board does not push it. */}
        <Show when={waitShown()} fallback={<div class="mypokoin-wait" aria-hidden="true" />}>
          <DeskPanel title="Listings" class="mypokoin-wait"><SkeletonThreads rows={6} /></DeskPanel>
        </Show>
      </Show>
      <Show when={tab().settingsTab}>
        <div class="mypokoin-settings">
          <section class="mypokoin-card">
            <div class="mypokoin-panel-head">
              <div>
                <h2>Shipping</h2>
                <p class="mypokoin-help">Ship-from country is saved on your profile and copied onto every physical listing.</p>
              </div>
              <a class="btn" href="/profile">Edit shipping</a>
            </div>
          </section>
          <section class="mypokoin-card">
            <div class="mypokoin-panel-head">
              <div>
                <h2>Pricing defaults</h2>
                <p class="mypokoin-help">Which market the listings board opens on.</p>
              </div>
            </div>
            <PricerDefaults
              preview={props.preview}
              settings={pricerDefaults()}
              onSaved={(next, rate) => {
                setPricerDefaults(() => next);
                // The pricer's money labels follow a settings save at once;
                // the answer carries the fresh rate for a new currency.
                pricing.setPricerSettings(() => next);
                if (rate !== undefined) pricing.setCurrencyRate(() => rate);
              }}
            />
          </section>
          <section class="mypokoin-card">
            <div class="mypokoin-panel-head">
              <div>
                <h2>Connections</h2>
                <p class="mypokoin-help">CardTrader and Power Tools stay linked from Profile. Zero picking uses the same seller.</p>
              </div>
              <a class="btn" href="/profile">Open Profile</a>
            </div>
          </section>
          <section class="mypokoin-card is-danger">
            <div class="mypokoin-panel-head">
              <div>
                <h2>Danger zone</h2>
                <p class="mypokoin-help">Deletes every Pokoin listing. CardTrader stock stays until you sync again.</p>
              </div>
            </div>
            <div class="danger-row">
              <Show
                when={!props.preview}
                fallback={<button type="button" class="btn ghost" disabled>Delete all Pokoin listings</button>}
              >
                <WipeAllInventory onError={(message) => setError(message)} />
              </Show>
            </div>
          </section>
        </div>
      </Show>
      <Show when={tab().pricerTab}>
        <Show when={props.preview || accountSilver()} fallback={<SilverPricingGate />}>
          <PricerTab
            pricing={pricing}
            rows={rows() || []}
            preview={props.preview}
            onApplied={() => (props.preview ? undefined : reload().catch(() => {}))}
          />
        </Show>
      </Show>
      <Switch>
        <Match when={onListings() && locationName() && (rows() != null || boxRows().length > 0)}>
          <LocationBoard
            rows={boxRows()}
            location={locationName()}
            formatPrice={formatPrice}
            extraGamesLoading={boxExtraLoading()}
          />
        </Match>
        <Match when={onListings() && !locationName() && rows() && !rows().length}>
          <EmptyDesk
            title="No live listings"
            lede="Scan a pile with your phone, or import a spreadsheet."
          >
            <a class="btn" href="/inventory/scan">Scan cards</a>
            <a class="btn ghost" href="/mypokoin/spreadsheet">Sell via spreadsheet</a>
            <a class="btn ghost" href="/mypokoin/import">Export CSV</a>
            <a class="btn ghost" href="/marketplace">Find a card</a>
          </EmptyDesk>
        </Match>
        <Match when={onListings() && !locationName() && rows()?.length}>
          <InventoryBoard
            rows={rows()}
            formatPrice={formatPrice}
            priceCurrency={sellerCurrency()}
            showHeader={false}
            showSummary={false}
            defaultSource={props.preview ? '' : (pricerDefaults()?.defaultSource || '')}
            autoMarketColumn={pricerDefaults()?.autoMarketColumn === true}
            preview={props.preview}
            previewComps={props.preview ? previewComps() : undefined}
            onRowSaved={(saved) => paintRows(applyEditedRow(rows(), saved))}
            onRowRemoved={(id) => paintRows(removeListingRow(rows(), id))}
            onBulkApplied={(updated, removedIds) => paintRows(applyBulkEditedRows(rows(), updated, removedIds))}
            pricing={pricing}
            onApplied={() => (props.preview ? undefined : reload().catch(() => {}))}
          />
        </Match>
      </Switch>
    </div>
  );
}

/**
 * Pokémon seller stock desk: /mypokoin and its
 * import / settings / collection / location tabs. Seller inventory lists only
 * active or paused rows with stock (liveInventoryListings, D00005R).
 */
export default function Inventory() {
  const location = useLocation();
  const [params] = useSearchParams();
  const isDecksTab = () => String(location.pathname || '').replace(/\/+$/, '') === '/mypokoin/collection/decks';
  return (
    <Show
      when={untrack(() => allowMypokoinPreview(params))}
      fallback={(
        <Show when={!isDecksTab()} fallback={<InventoryDesk />}>
          <SignedIn early from={untrack(() => location.pathname) || '/mypokoin'}>
            <InventoryDesk />
          </SignedIn>
        </Show>
      )}
    >
      <InventoryDesk preview />
    </Show>
  );
}
