import { createEffect, createMemo, createSignal, For, onSettled, Repeat, Show, untrack } from 'solid-js';
import { useLocation, useParams } from '@solidjs/router';
import { EXPANSION_PAGE, fetchExpansion, fetchExpansionCards, peekExpansion, prettySlug } from '@market/api.js';
import { bundleReference, writeListingDrag } from '@market/chat-listing.js';
import { resolveExpansionNationality } from '@market/expansion-print.js';
import { printFlagFromNationality } from '@market/locale.js';
import { isSetDeskCard, searchPrintLang, searchRarity, uniqueSearchOptions } from '@market/search-filters.js';
import { cardIsFirstEdition, cardIsReverse, filterExpansionCards } from '@market/expansion-filters.js';
import { languageFlagSrc, rarityAssetForName } from '@market/filter-icons.js';
import { rarityIconSrc } from '@market/listing-meta.js';
import { setSeoTitle } from '@market/seo.js';
import { setDeskSkeletonCount } from '@market/set-desk-preview.js';
import { expansionLogoSrc, eraHref, tcgEra } from '@market/set-logos.js';
import { defaultExpansionSort, expansionTilesReady, hasOfficialSetList } from '@market/set-official-lists.js';
import { computeSetOwnership } from '@market/set-ownership.js';
import { Action, track } from '@market/track.js';
import { signedIn } from '../stores/auth.js';
import { ownedCardIndex } from '../stores/owned-cards.js';
import ExpansionMark from '../components/ExpansionMark.jsx';
import FilterMenu from '../components/FilterMenu.jsx';
import SetOwnershipBadge from '../components/SetOwnershipBadge.jsx';
import CardSelectGrid from '../components/CardSelectGrid.jsx';
import CardTile from '../components/CardTile.jsx';
import { SkeletonTile } from '../components/Carousel.jsx';
import { Alert, EmptyDesk, PageHead } from '../components/Desk.jsx';
import SeoCrumbs from '../components/desk/SeoCrumbs.jsx';
import SeoHead from '../components/SeoHead.jsx';
import { rememberView, restoreScroll, restoredView } from '../lib/scroll-restore.js';

const VIEW_KEY = 'pokoin.expansionView';

/** Sets whose printed symbol is the franchise logo itself, so its wordmark is that
    same artwork: painting both would show two identical logos on the head. */
const NO_DISTINCT_SYMBOL_SLUGS = new Set(['base-set']);

/** The three-state menus: their rows are fixed, only the value moves. */
const REVERSE_OPTIONS = [
  { value: 'any', label: 'Reverse: any', iconSrc: rarityIconSrc('reverse'), iconMuted: true },
  { value: 'yes', label: 'Reverse', iconSrc: rarityIconSrc('reverse') },
  { value: 'no', label: 'Not reverse', iconSrc: rarityIconSrc('standard') },
];

const FIRST_EDITION_OPTIONS = [
  { value: 'any', label: '1st Ed.: any', iconSrc: rarityIconSrc('stamped'), iconMuted: true },
  { value: 'yes', label: '1st Ed.', iconSrc: rarityIconSrc('stamped') },
  { value: 'no', label: 'Unlimited', iconSrc: rarityIconSrc('standard') },
];

const LISTED_OPTIONS = [
  { value: 'any', label: 'Listed: any', icon: 'coin', iconMuted: true },
  { value: 'yes', label: 'Has PKN', icon: 'coin' },
  { value: 'no', label: 'No price', icon: 'no-price' },
];

function readView() {
  try {
    const stored = localStorage.getItem(VIEW_KEY);
    if (stored === 'list' || stored === 'grid') {
      return stored;
    }
  } catch {
    /* private mode */
  }
  return 'grid';
}

function GridIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true" fill="currentColor">
      <rect x="2.5" y="2.5" width="6.5" height="6.5" rx="1.2" />
      <rect x="11" y="2.5" width="6.5" height="6.5" rx="1.2" />
      <rect x="2.5" y="11" width="6.5" height="6.5" rx="1.2" />
      <rect x="11" y="11" width="6.5" height="6.5" rx="1.2" />
    </svg>
  );
}

function ListIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true" fill="currentColor">
      <rect x="2.5" y="3.2" width="4.2" height="3.6" rx="0.8" />
      <rect x="8.2" y="3.8" width="9.3" height="2.4" rx="0.8" />
      <rect x="2.5" y="8.2" width="4.2" height="3.6" rx="0.8" />
      <rect x="8.2" y="8.8" width="9.3" height="2.4" rx="0.8" />
      <rect x="2.5" y="13.2" width="4.2" height="3.6" rx="0.8" />
      <rect x="8.2" y="13.8" width="9.3" height="2.4" rx="0.8" />
    </svg>
  );
}

function sameCrumbs(a, b) {
  return JSON.stringify(a) === JSON.stringify(b);
}

/** The payload without its card list (the cards are their own signal). */
function infoOf(payload) {
  if (!payload) return null;
  const { cards: _cards, ...rest } = payload;
  return rest;
}

/**
 * Set desk. Waits for the whole set walk
 * (or the prebuilt snapshot) before painting tiles, then renders every loaded
 * card; Official order where a printed checklist exists (D00003F). Back
 * restores the filters and view of that history entry (D00005C).
 */
function SetDesk(props) {
  const slug = untrack(() => props.slug);
  const location = useLocation();
  const href = untrack(() => `${location.pathname}${location.search}`);
  const restored = restoredView(href);
  const restoredHere = restored?.slug === slug ? restored : null;
  const cached = peekExpansion({ slug, limit: EXPANSION_PAGE, offset: 0 });
  const seed = expansionTilesReady(cached, slug, cached?.expansion?.name) ? cached : null;

  const [info, setInfo] = createSignal(infoOf(seed));
  // Plain rows, not a store: every filter keystroke re-runs filter + sort over
  // the whole set, and store proxies would track each field it reads. The grid
  // is keyed by card id, so a refetched list patches its tiles in place.
  const [cards, setCards] = createSignal(seed?.cards || []);
  // Plain mirrors: Load more reads them before the signals flush.
  let infoNow = infoOf(seed);
  let cardsNow = seed?.cards || [];

  const [error, setError] = createSignal('');
  const [query, setQuery] = createSignal(String(restoredHere?.query || ''));
  const [sort, setSort] = createSignal(restoredHere?.sort || defaultExpansionSort(slug));
  const [rarity, setRarity] = createSignal(String(restoredHere?.rarity || ''));
  const [language, setLanguage] = createSignal(String(restoredHere?.language || ''));
  const [reverse, setReverse] = createSignal(restoredHere?.reverse || 'any');
  const [firstEdition, setFirstEdition] = createSignal(restoredHere?.firstEdition || 'any');
  const [listed, setListed] = createSignal(restoredHere?.listed || 'any');
  const [view, setView] = createSignal(readView());
  let disposed = false;
  let stopRestore = () => {};

  function putPayload(next) {
    infoNow = infoOf(next);
    cardsNow = next?.cards || [];
    setInfo(() => infoNow);
    setCards(() => cardsNow);
  }

  function notReady(data) {
    return { expansion: data?.expansion || null, cards: [], hasMore: true };
  }

  fetchExpansion({
    slug,
    limit: EXPANSION_PAGE,
    offset: 0,
    onUpdate: (data) => {
      if (disposed || !data) {
        return;
      }
      document.title = setSeoTitle(data.expansion?.name || prettySlug(slug));
      putPayload(expansionTilesReady(data, slug, data.expansion?.name) ? data : notReady(data));
    },
  })
    .then((data) => {
      if (disposed) {
        return null;
      }
      document.title = setSeoTitle(data?.expansion?.name || prettySlug(slug));
      setError('');
      const shortPage = (data?.cards?.length || 0) > 0 && data.cards.length < EXPANSION_PAGE;
      if (shortPage || expansionTilesReady(data, slug, data?.expansion?.name)) {
        putPayload(shortPage ? { ...data, hasMore: false } : data);
        // A snapshot is the whole set; only a live first page walks on.
        if (shortPage || data?.fromSnapshot) return null;
      } else {
        putPayload(notReady(data));
      }
      return fetchExpansionCards({ slug, expansionName: data?.expansion?.name });
    })
    .then((full) => {
      if (disposed || !full?.cards?.length) {
        return;
      }
      putPayload({
        ...(full || {}),
        cards: full.cards,
        hasMore: Boolean(full.hasMore),
        expansion: full.expansion,
      });
    })
    .catch((err) => {
      if (!disposed) {
        setError(err.message || 'Expansion failed.');
      }
    });

  onSettled(() => () => {
    disposed = true;
    stopRestore();
  });

  async function loadMore() {
    const data = await fetchExpansion({
      slug,
      expansionName: infoNow?.expansion?.name,
      limit: EXPANSION_PAGE,
      offset: cardsNow.length,
    });
    if (disposed) return;
    const extra = data.cards || [];
    const current = infoNow;
    const cardCount = Number(
      current?.expansion?.cardCount ||
      data?.expansion?.cardCount ||
      current?.total ||
      data?.total ||
      0,
    );
    putPayload({
      ...data,
      cards: [...cardsNow, ...extra],
      total: cardCount || current?.total || data?.total,
      expansion: {
        ...(current?.expansion || {}),
        ...(data.expansion || {}),
        ...(cardCount > 0 ? { cardCount } : {}),
      },
    });
    if (extra[0]) {
      track(Action.loadMore, extra[0], { query: slug });
    }
  }

  function changeView(next) {
    setView(next);
    try {
      localStorage.setItem(VIEW_KEY, next);
    } catch {
      /* private mode */
    }
  }

  function clearFilters() {
    setQuery('');
    setSort(defaultExpansionSort(slug));
    setRarity('');
    setLanguage('');
    setReverse('any');
    setFirstEdition('any');
    setListed('any');
  }

  const name = () => info()?.expansion?.name || prettySlug(slug);
  const tilesReady = () => expansionTilesReady(info(), slug, name());
  const loading = () => !error() && !tilesReady();
  const wordmark = () => expansionLogoSrc(info()?.expansion || { slug, name: name() });
  // The set mark belongs beside the set name; a set whose mark only repeats its
  // wordmark keeps the wordmark alone.
  const showTitleMark = () => !(wordmark() && NO_DISTINCT_SYMBOL_SLUGS.has(slug));
  const printFlag = () => printFlagFromNationality(resolveExpansionNationality({
    ...(info()?.expansion || {}),
    slug,
    name: name(),
  }));
  const fallbackLang = () => searchPrintLang({ nationality: info()?.expansion?.nationality });
  const deskCards = createMemo(() => cards().filter(isSetDeskCard));
  const rarities = createMemo(() => uniqueSearchOptions(deskCards(), searchRarity));
  const langs = createMemo(() => {
    const fromCards = uniqueSearchOptions(deskCards(), searchPrintLang);
    return fromCards.length ? fromCards : (fallbackLang() ? [fallbackLang()] : []);
  });
  // A filter a set cannot answer is not offered at all: an EB-05 with no reverse
  // or 1st Edition print would only waste a place in the row.
  const hasReverse = createMemo(() => deskCards().some((card) => cardIsReverse(card)));
  const hasFirstEdition = createMemo(() => deskCards().some((card) => cardIsFirstEdition(card)));
  const shown = createMemo(() => filterExpansionCards(deskCards(), {
    query: query(),
    sort: sort(),
    rarity: rarity(),
    language: language(),
    fallbackLang: fallbackLang(),
    reverse: reverse(),
    firstEdition: firstEdition(),
    listed: listed(),
    expansionSlug: slug,
    expansionName: name(),
  }));
  const defaultSort = () => defaultExpansionSort(slug, name());
  const officialSort = () => hasOfficialSetList(slug, name());
  const deskList = createMemo(() => filterExpansionCards(deskCards(), {
    sort: defaultSort(),
    expansionSlug: slug,
    expansionName: name(),
  }));
  const deskTotal = () => deskList().length;
  const ownership = createMemo(() => computeSetOwnership(deskList(), ownedCardIndex()));
  const ownershipTitle = () => {
    const stats = ownership();
    if (!signedIn()) return 'Sign in to track cards from your collection and listings';
    if (!stats.owned) return '0 cards owned in your collection or active listings';
    const parts = [];
    if (stats.inCollection) parts.push(`${stats.inCollection.toLocaleString()} in collection`);
    if (stats.inListings) parts.push(`${stats.inListings.toLocaleString()} listed`);
    return parts.length
      ? `${stats.owned.toLocaleString()} owned of ${stats.total.toLocaleString()} · ${parts.join(', ')}`
      : `${stats.owned.toLocaleString()} owned of ${stats.total.toLocaleString()}`;
  };
  const filtersOn = () => Boolean(query().trim())
    || Boolean(rarity())
    || Boolean(language())
    || reverse() !== 'any'
    || firstEdition() !== 'any'
    || listed() !== 'any'
    || sort() !== defaultSort();
  const eraName = () => tcgEra(info()?.expansion || { slug, name: name(), set: name() });
  const eraPath = () => (eraName() ? eraHref(eraName()) : '');
  const ledeText = () => (loading()
    ? 'Loading cards…'
    : `${(deskTotal() || shown().length).toLocaleString()} cards${eraName() ? ` in ${eraName()}` : ''}.`);
  // Skeletons only while the set is really loading, at most three rows. Loaded
  // cards always render (images are loading="lazy"); off-screen tiles skip
  // layout via content-visibility (.set-desk .grid > .tile).
  const walkSkeletons = () => Math.min(21, setDeskSkeletonCount(info()?.expansion, 14));

  // Back arrival: chase the saved offset once the restored tiles are mounted.
  let restoreArmed = Boolean(restoredHere);
  createEffect(
    () => tilesReady() && shown().length > 0,
    (ready) => {
      if (!ready || !restoreArmed) return;
      restoreArmed = false;
      stopRestore = restoreScroll(href);
    },
  );

  createEffect(
    () => ({
      slug,
      query: query(),
      sort: sort(),
      rarity: rarity(),
      language: language(),
      reverse: reverse(),
      firstEdition: firstEdition(),
      listed: listed(),
    }),
    (state) => {
      rememberView(href, state);
    },
  );

  // One list per distinct trail: SeoCrumbs keys its links by object identity.
  const crumbs = createMemo(() => [
    { name: 'Marketplace', href: '/marketplace' },
    { name: 'Sets', href: '/marketplace/sets' },
    eraName() && eraPath() ? { name: eraName(), href: eraPath() } : null,
    { name: name() },
  ], { equals: sameCrumbs });

  const sortOptions = () => [
    ...(officialSort() ? [{ value: 'official', label: 'Official', icon: 'official' }] : []),
    { value: 'number', label: 'Number', icon: 'number' },
    { value: 'name', label: 'Name (A → Z)', icon: 'alpha' },
    { value: 'price-asc', label: 'Price: low', icon: 'price-asc' },
    { value: 'price-desc', label: 'Price: high', icon: 'price-desc' },
  ];

  const languageOptions = () => [
    { value: '', label: 'Any language', icon: 'globe' },
    ...langs().map((value) => {
      const flag = languageFlagSrc(value);
      return flag
        ? { value, label: value, iconSrc: flag, iconClass: 'is-flag' }
        : { value, label: value, icon: 'globe' };
    }),
  ];

  const rarityOptions = () => [
    { value: '', label: 'Any rarity', icon: 'sparkle' },
    ...rarities().map((value) => ({ value, label: value, iconSrc: rarityAssetForName(value) })),
  ];

  function trackHeroSpotlight(event) {
    const el = event.currentTarget;
    if (!el || typeof el.getBoundingClientRect !== 'function') return;
    const rect = el.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    const x = Math.round(((event.clientX - rect.left) / rect.width) * 100);
    const y = Math.round(((event.clientY - rect.top) / rect.height) * 100);
    el.style.setProperty('--mx', `${Math.max(0, Math.min(100, x))}%`);
    el.style.setProperty('--my', `${Math.max(0, Math.min(100, y))}%`);
  }

  function clearHeroSpotlight(event) {
    const el = event.currentTarget;
    if (!el) return;
    el.style.removeProperty('--mx');
    el.style.removeProperty('--my');
  }

  return (
    <div class="page desk set-desk" aria-busy={loading() ? 'true' : undefined}>
      <SeoHead title={setSeoTitle(name())} description={ledeText()} canonical={`/marketplace/sets/${slug}`} />
      <SeoCrumbs items={crumbs()} />
      <PageHead
        class="set-hero-head"
        kicker="Set"
        title={name()}
        printFlag={printFlag()}
        onPointerMove={trackHeroSpotlight}
        onPointerLeave={clearHeroSpotlight}
        meta={
          <SetOwnershipBadge
            loading={loading()}
            stats={ownership()}
            signedIn={signedIn()}
            title={ownershipTitle()}
          />
        }
        titleMark={showTitleMark() ? (
          /* Trainer Kit halves: the mascot stamp is the set mark (ExpansionMark). */
          <span class="set-shortcut set-title-mark" aria-hidden="true">
            <ExpansionMark
              class="set-sym"
              slug={slug}
              setName={name()}
              symbolUrl={info()?.expansion?.defaultSymbolUrl || info()?.expansion?.symbolImageUrl}
            />
          </span>
        ) : null}
      >
        <Show when={wordmark()}>
          <img
            class="set-wordmark"
            src={wordmark()}
            alt=""
            draggable="true"
            onDragStart={(event) => writeListingDrag(event, bundleReference({
              kind: 'expansion',
              slug,
              name: name(),
              imageUrl: wordmark(),
              path: `/marketplace/sets/${slug}`,
            }))}
          />
        </Show>
      </PageHead>
      <form
        class="set-browse"
        onSubmit={(event) => event.preventDefault()}
        aria-label="Search and filter this set"
      >
        <div class="set-browse-bar">
          <label class="set-search">
            <span class="sr-only">Search this set</span>
            <input
              type="search"
              value={query()}
              onInput={(event) => setQuery(event.currentTarget.value)}
              placeholder="Search this set…"
              autocomplete="off"
              enterkeyhint="search"
            />
            <span class="set-search-go" aria-hidden="true">
              <svg viewBox="0 0 20 20">
                <circle cx="8.5" cy="8.5" r="5.2" fill="none" stroke="currentColor" stroke-width="1.8" />
                <path d="M12.4 12.4 17 17" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
              </svg>
            </span>
          </label>
          <label class="sort">
            Sort by
            <FilterMenu
              name="Sort by"
              value={sort()}
              options={sortOptions()}
              onChange={setSort}
            />
          </label>
        </div>
        <div class="set-filters">
          <Show when={langs().length > 1 || Boolean(language())}>
            <label class="sort">
              <span class="set-filter-name">Language</span>
              <FilterMenu
                name="Language"
                value={language()}
                options={languageOptions()}
                onChange={setLanguage}
              />
            </label>
          </Show>
          <Show when={rarities().length > 1 || Boolean(rarity())}>
            <label class="sort">
              <span class="set-filter-name">Rarity</span>
              <FilterMenu
                name="Rarity"
                value={rarity()}
                options={rarityOptions()}
                onChange={setRarity}
              />
            </label>
          </Show>
          <Show when={hasReverse() || reverse() !== 'any'}>
            <label class="sort">
              <span class="set-filter-name">Reverse</span>
              <FilterMenu
                name="Reverse"
                value={reverse()}
                options={REVERSE_OPTIONS}
                onChange={setReverse}
              />
            </label>
          </Show>
          <Show when={hasFirstEdition() || firstEdition() !== 'any'}>
            <label class="sort">
              <span class="set-filter-name">First edition</span>
              <FilterMenu
                name="1st Ed."
                value={firstEdition()}
                options={FIRST_EDITION_OPTIONS}
                onChange={setFirstEdition}
              />
            </label>
          </Show>
          <label class="sort">
            <span class="set-filter-name">Listed</span>
            <FilterMenu
              name="Listed"
              value={listed()}
              options={LISTED_OPTIONS}
              onChange={setListed}
            />
          </label>
          <Show when={filtersOn()}>
            <button class="linkish" type="button" onClick={clearFilters}>
              Clear
            </button>
          </Show>
        </div>
        {/* Outside the browse bar: the pinned buttons stay last in Tab order. */}
        <div class="set-view" role="group" aria-label="View">
          <button
            type="button"
            class={view() === 'grid' ? 'on' : ''}
            aria-pressed={view() === 'grid' ? 'true' : 'false'}
            aria-label="Grid view"
            onClick={() => changeView('grid')}
          >
            <GridIcon />
          </button>
          <button
            type="button"
            class={view() === 'list' ? 'on' : ''}
            aria-pressed={view() === 'list' ? 'true' : 'false'}
            aria-label="List view"
            onClick={() => changeView('list')}
          >
            <ListIcon />
          </button>
        </div>
        <Show when={!loading() && filtersOn()}>
          <p class="result-count">
            <strong>{shown().length.toLocaleString()}</strong> matching
          </p>
        </Show>
      </form>
      <Alert message={error()} />
      <Show
        when={!(!loading() && deskCards().length && !shown().length)}
        fallback={(
          <EmptyDesk title="No cards match" lede="Clear a filter or try a shorter name or collector number.">
            <button class="btn" type="button" onClick={clearFilters}>Clear filters</button>
          </EmptyDesk>
        )}
      >
        <CardSelectGrid class={view() === 'list' ? 'grid is-list' : 'grid'} cards={loading() ? [] : shown()}>
          <Show
            when={!loading()}
            fallback={<Repeat count={walkSkeletons()}>{() => <SkeletonTile layout={view()} quote={view() !== 'list'} />}</Repeat>}
          >
            <For each={shown()} keyed={(card) => card.id}>
              {(card, index) => <CardTile card={card()} rank={index()} layout={view()} eagerLimit={14} />}
            </For>
          </Show>
        </CardSelectGrid>
      </Show>
      <Show when={info()?.hasMore && !query().trim() && !loading()}>
        <button class="more" type="button" onClick={loadMore}>Load more</button>
      </Show>
    </div>
  );
}

/** /marketplace/sets/:slug — one desk per slug, so a set never paints another set's state. */
export default function Expansion() {
  const params = useParams();
  return (
    <Show when={params.slug} keyed>
      {(slug) => <SetDesk slug={slug} />}
    </Show>
  );
}
