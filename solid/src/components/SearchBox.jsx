import { createEffect, createMemo, createSignal, For, onSettled, Show, untrack } from 'solid-js';
import { Portal } from '@solidjs/web';
import { useLocation } from '@solidjs/router';
import { useGameNavigate } from '../lib/game-navigate.js';
import {
  cardFromAutocomplete,
  cardHref,
  fetchArtist,
  fetchExpansionCards,
  fetchNamePrintings,
  fetchSearch,
  fetchSellerSearchWithAssociates,
  fetchSuggest,
  fetchTrendingSearches,
  imageSrc,
  peekTrendingSearches,
  warmupCard,
} from '@market/api.js';
import { resolveArtLayout } from '@market/art-cut.js';
import {
  albumShade,
  deskTheme,
  fullArtRowTheme,
  peekFullArtShade,
  rememberCardBucket,
  rememberDeskIdentity,
  subscribeShadeBuckets,
  warmCardBucket,
  warmFullArtShade,
} from '@market/art-shade.js';
import { associateRoleLabel } from '@market/associate-roles.js';
import { compactQuery, suggestLiveReady } from '@market/compact-query.js';
import { isMonoFullArt } from '@market/full-art.js';
import { game, isPokemonGame, stripGamePrefix } from '@market/game.js';
import {
  clearRecentSearches,
  expandCommunityQuery,
  formatExpansionSummary,
  readRecentSearches,
  rememberRecentSearch,
  resolveTrendingChips,
  shouldFocusSearchOnSlash,
  tcgSearchPlaceholder,
} from '@market/tcg-search-enhance.js';
import { clipSuggestCollector, isOversizedCard, printingIdentity, suggestCardName, suggestTranslatedLine } from '@market/identity.js';
import { sellerHref } from '@market/listing-meta.js';
import { flagSrc, printFlagFromNationality, rowPrintBucket } from '@market/locale.js';
import { gamePrintConfig } from '@market/print-config.js';
import { prefersArtworkDelta, rarityRowTheme } from '@market/rarity-theme.js';
import { cdnFetchUrl, rasterSiblings } from '@market/image-urls.js';
import { prefetchSearchPage, takeHotSearchPage } from '@market/search-hot.js';
import { createPageMemo } from '@market/suggest-page-memo.js';
import { buildInterestProfile, personalPopup, predictInterest, readInterestEvents } from '@market/interest-profile.js';
import { fetchSearchRecall } from '@market/search-recall.js';
import { normalizeSearchTab, printingMatchesSearchTab, searchHref, uniqueSellers } from '@market/search-kind.js';
import { searchPageCount } from '@market/search-page-count.js';
import { warmupSearchUniverse } from '@market/search-warmup.js';
import { createSuggestFlip } from '@market/suggest-flip.js';
import { SUGGEST_SESSION_CLOSED, nextSuggestSession } from '@market/suggest-hold.js';
import { SUGGEST_REPAINT_MS, createRepaintGate } from '@market/suggest-repaint.js';
import {
  SUGGEST_ROTATE_HEAD,
  SUGGEST_ROTATE_POOL,
  nextRotateState,
  rotateTail,
  suggestRotateEnabled,
} from '@market/suggest-rotate.js';
import { pickSuggestHoverSrc, sameSuggestHoverBox, suggestHoverAllowed, suggestHoverBox } from '@market/suggest-hover.js';
import { SUGGEST_THUMB_EAGER, SUGGEST_THUMB_HIGH, collectPrintingThumbUrls, preloadSuggestThumbs } from '@market/suggest-images.js';
import { fitSuggestTitles } from '@market/suggest-title-fit.js';
import { Action, track } from '@market/track.js';
import { handOffCard } from '../lib/card-handoff.js';
import { printLang, printLangFor, searchLang } from '../stores/locale.js';
import CardArt from './CardArt.jsx';
import ExpansionMark from './ExpansionMark.jsx';
import SearchTabs from './SearchTabs.jsx';
import { GameSelect, LangToggle, PrintLangToggle } from './SearchToggles.jsx';
import { afterPaint as navigateAfterPaint } from '../lib/yield-nav.js';

// ---------------------------------------------------------------------------
// Lazy engine: one chunk (ranker + catalog), loaded on focus or first key.
// The same module market/src/search-recall.js loads, so one download serves both.
const [engine, setEngine] = createSignal(null);
let enginePromise = null;

export function loadSuggestEngine() {
  if (!enginePromise) {
    enginePromise = import('@market/suggest-engine.js').then(
      (module) => {
        setEngine(() => module);
        return module;
      },
      (error) => {
        enginePromise = null;
        throw error;
      },
    );
  }
  return enginePromise;
}

/** Printing pages already fetched for a lookup, shared by every keystroke (suggest-page-memo.js). */
export const suggestPage = createPageMemo(fetchSuggest);
/** How long typing must pause before the results-page total is asked for. */
const RESULTS_COUNT_DELAY_MS = 150;
/** Longest query the box keeps: a 5000-character paste froze ranking for about a minute. */
const SEARCH_MAX_CHARS = 200;

/**
 * Evaluate the engine on search intent (pointer over, pointer down, focus,
 * first key), after the browser paints that interaction. Nothing in the HTML
 * downloads it earlier: index.html carries no prefetch for it (vite.config.js).
 */
function loadSuggestEngineOnIntent() {
  if (enginePromise) return;
  afterPaint(() => loadSuggestEngine().catch(() => {}));
}

/** Same minimum as suggest-live (3 compact chars, 2 for kanji / hangul / kana). */
const liveReady = (text) => (engine() ? engine().suggestLiveReady(text) : suggestLiveReady(text));

/**
 * The search language's localized card names (localized-names.js): `evoli`
 * under French ranks and recalls Eevee. Each language is a lazy chunk; the
 * popup re-ranks once it lands.
 */
const [namesTick, setNamesTick] = createSignal(0);
function ensureLocalizedNames(live, lang) {
  if (!live || live.localizedNamesReady(lang)) return Promise.resolve();
  return live.loadLocalizedNames(lang).then((ok) => {
    if (ok) setNamesTick((tick) => tick + 1);
  });
}

/** ARIA state attributes keep "false" (a bare false would drop the attribute). */
const ariaBool = (value) => (value ? 'true' : 'false');

/** Run `fn` after the browser has painted the current frame. */
function afterPaint(fn) {
  if (typeof requestAnimationFrame !== 'function') return setTimeout(fn, 0);
  return requestAnimationFrame(() => setTimeout(fn, 0));
}

// The same printing object is mapped by flat(), every row memo and the thumb
// effect: map it once. Keys are the objects paintCatalogGroups returned.
const cardCache = new WeakMap();
function cardOf(printing) {
  let card = cardCache.get(printing);
  if (!card) {
    card = cardFromAutocomplete(printing);
    cardCache.set(printing, card);
  }
  return card;
}
const thumbCache = new WeakMap();
function thumbOf(card) {
  let src = thumbCache.get(card);
  if (src === undefined) {
    src = imageSrc(card, 'suggest');
    thumbCache.set(card, src);
  }
  return src;
}

function suggestThumbSrc(printing) {
  const live = engine();
  const card = cardOf(printing);
  if (live && (live.isLiveStub(card) || live.isLiveStub(printing))) return '';
  return thumbOf(card);
}

function flattenSuggestRows(groups) {
  const rows = [];
  const seen = new Set();
  let prevGroup = null;
  (groups || []).forEach((group) => {
    (group.printings || []).forEach((printing) => {
      if (!printing || typeof printing !== 'object') return;
      const card = cardOf(printing);
      if (!card.id) return;
      const key = String(card.id);
      if (seen.has(key)) return;
      seen.add(key);
      const groupName = group.name;
      rows.push({
        key,
        printing,
        card,
        group,
        groupName,
        groupStart: rows.length > 0 && group !== prevGroup,
        optionId: `suggest-${card.id}`,
      });
      prevGroup = group;
    });
  });
  return rows;
}

/**
 * Page every catalogRecall lookup of `text` through `suggestPage`, the way the
 * progressive pool does, remembering each page in the suggest-live cache.
 * `onPage(page, incoming)` runs per page; `alive()` false stops between pages
 * (returns 'stale' when a page landed after that). Shared by the pool and
 * prewarmSuggest, so a warmed query hits exactly the same memo keys.
 */
async function pageUniverse(live, text, { lang, signal, alive = () => true, onPage } = {}) {
  for (const lookup of live.catalogRecall(text, { lang })) {
    if (!alive()) return 'stopped';
    let offset = 0;
    let chunks = 0;
    let fetched = 0;
    const compactLength = compactQuery(lookup).length;
    const budget = live.recallChunkBudget(text, lookup);
    while (alive()) {
      const size = live.chunkSize(chunks);
      const page = await suggestPage(lookup, {
        // The print chip never changes what the server pages (api.js always asks
        // with print_language=all and narrows locally), and naming the game keeps
        // these pages apart from another TCG's for the same text.
        limit: size, offset, progressive: true, hydrate: true, signal, lang, game: 'pokemon',
      });
      if (!alive()) return 'stale';
      live.rememberSuggestGroups(page?.groups, { searchLang: lang });
      const incoming = (page?.groups || []).reduce((sum, group) => sum + (group.printings || []).length, 0);
      onPage?.(page, incoming);
      fetched += incoming;
      chunks += 1;
      offset = Number.isFinite(Number(page?.nextOffset)) ? Number(page.nextOffset) : offset + incoming;
      const exhaustive = page?.exhaustive === true || incoming < size;
      if (exhaustive || incoming === 0) break;
      if (fetched >= budget.rows || chunks >= budget.chunks) break;
      // One letter prefetches a page. A real name keeps paging its printings.
      if (compactLength <= 2) break;
    }
  }
  return 'done';
}

/** The name / artist / set catalogs the local resolver points `text` at. */
function catalogTargets(live, text, lang) {
  const targets = [];
  const prefixName = live.earlySetPrefixName(text, { lang });
  if (prefixName) targets.push({ key: `prefix-name:${lang}:${prefixName}`, kind: 'name', name: prefixName });
  const resolved = live.resolveSuggestQuery(text);
  if (resolved?.best) {
    for (const entity of resolved.best.entities.artist) {
      const span = resolved.best.spans?.find((row) => row.candidate?.slug === entity.slug);
      if (entity.slug && compactQuery(span?.raw || '').length >= 3) {
        targets.push({ key: `artist:${entity.slug}`, kind: 'artist', slug: entity.slug });
      }
    }
    for (const entity of resolved.best.entities.set) {
      if (entity.slug) targets.push({ key: `set:${entity.slug}`, kind: 'set', slug: entity.slug });
    }
  }
  const intent = live.catalogIntent(text);
  const legacyKey = live.catalogCacheKey(intent);
  if (legacyKey && intent.slug) targets.push({ key: legacyKey, kind: intent.kind, slug: intent.slug });
  const seen = new Set();
  return targets.filter((target) => {
    if (seen.has(target.key) || live.cachedPrintings(target.key).length) return false;
    seen.add(target.key);
    return true;
  });
}

/**
 * One catalog's cards, remembered: `{ cards }` once landed. `thumbs` says whether
 * those rows are about to paint: a warm that only fills the caches must not spend
 * the visit's bandwidth on pictures nobody has seen yet.
 */
function hydrateTarget(live, target, lang, { signal } = {}, thumbs = true) {
  const landed = (cards, remember) => {
    live.rememberPrintings(target.key, cards);
    if (remember) live.rememberSuggestGroups(live.groupsFromCards(cards));
    if (thumbs) preloadSuggestThumbs(collectPrintingThumbUrls(live.groupsFromCards(cards), suggestThumbSrc));
    return { cards };
  };
  if (target.kind === 'name') {
    return fetchNamePrintings(target.name, { lang, signal }).then((cards) => landed(cards, false));
  }
  if (target.kind === 'artist') {
    return fetchArtist(target.slug, { limit: 80, signal }).then((data) => landed(live.cardsWithCatalogArtist(data), true));
  }
  // A matching name may sit beyond the first set page: hydrate the whole catalog.
  return fetchExpansionCards({ slug: target.slug }).then((data) => landed(data?.cards || [], true));
}

/** Thumbs + per-card shade buckets for rows about to show (the popup's `flat` effect). */
function warmRows(rows, preloadRows = rows) {
  preloadSuggestThumbs(
    collectPrintingThumbUrls([{ printings: preloadRows.map((row) => row.printing) }], suggestThumbSrc),
    { first: true },
  );
  const live = engine();
  for (const row of rows) {
    const card = row.card;
    if (!card.id || (live && live.isLiveStub(card))) continue;
    rememberDeskIdentity(card);
    if (isPokemonGame() && isMonoFullArt({ ...card, name: suggestCardName(card, row.groupName) })) {
      warmFullArtShade(card.id, thumbOf(card));
    }
    const shade = albumShade(card);
    if (shade) {
      rememberCardBucket(card.id, shade);
      continue;
    }
    warmCardBucket(card.id, thumbOf(card));
  }
}

/** Resolves once `url` loaded or failed (never rejects). */
function loadedImage(url) {
  return new Promise((resolve) => {
    if (!url || typeof Image === 'undefined') {
      resolve();
      return;
    }
    const img = new Image();
    img.onload = resolve;
    img.onerror = resolve;
    img.src = url;
  });
}

const prewarmed = new Map();
/** One chip warm at a time: a newer chip supersedes an abandoned one's pages. */
let prewarmAbort = null;

/**
 * Run a whole query ahead of time (the landing's Popular chips): the engine,
 * every suggest page and catalog the popup would read, and the results-page
 * total, all in the caches the popup reads. With `thumbs`, the first rows'
 * pictures are loaded and their shades warmed too. A chip filled with
 * `fillSuggest` then paints its final list in its first frame: no
 * "Searching…", no re-rank, no count change. Ranking is untouched: the popup
 * still ranks at paint time, it just finds everything already there.
 */
export function prewarmSuggest(text, { lang, printLang: print = 'all', tab = 'singles', thumbs = false } = {}) {
  const q = String(text || '').trim();
  if (!q) return Promise.resolve();
  const key = `${lang}\0${print}\0${tab}\0${q}`;
  let entry = prewarmed.get(key);
  if (!entry) {
    // The chip the pointer left keeps asking for pages nobody will read, and its
    // rows land in the caches the next chip paints from. Supersede it (PH-05 §5.2).
    if (prewarmAbort) prewarmAbort.abort();
    const controller = new AbortController();
    prewarmAbort = controller;
    entry = {
      data: (async () => {
        const live = await loadSuggestEngine();
        await ensureLocalizedNames(live, lang);
        await Promise.all([
          pageUniverse(live, q, { lang, signal: controller.signal }),
          ...catalogTargets(live, q, lang).map((target) => hydrateTarget(live, target, lang, { signal: controller.signal }, thumbs).catch(() => null)),
          prefetchSearchPage(q, lang, { fetchSearchPage: fetchSearchRecall, tab, printLang: print, signal: controller.signal }).catch(() => null),
        ]);
        return live;
      })(),
      thumbs: null,
    };
    entry.data.catch(() => prewarmed.delete(key));
    prewarmed.set(key, entry);
  }
  if (!thumbs) return entry.data;
  entry.thumbs ||= entry.data.then((live) => {
    const paint = (limit) => live.paintCatalogGroups(q, { printLang: print, searchLang: lang, kind: tab, limit });
    const interest = buildInterestProfile(readInterestEvents('pokemon'), { print, eraOf: live.matchTcgEra });
    const rows = flattenSuggestRows(personalPopup(paint, q, interest, { eraOf: live.matchTcgEra }));
    warmRows(rows);
    // The <img> CardArt renders first for each row in view (its first raster sibling).
    const urls = rows.slice(0, SUGGEST_THUMB_EAGER).map((row) => cdnFetchUrl(rasterSiblings(suggestThumbSrc(row.printing))[0] || '')).filter(Boolean);
    return Promise.all(urls.map(loadedImage));
  });
  return entry.thumbs;
}

/**
 * Put a whole query in the box at once (a landing Popular chip): `term`
 * commits with the input instead of a paint later, so after prewarmSuggest
 * the popup's first frame is the final list. `input` is the SearchBox field.
 */
export function fillSuggest(input, value) {
  input.dispatchEvent(new CustomEvent('suggest-fill', { detail: String(value || '') }));
}

/** Dividers follow the groups that are actually next to each other after a rotation. */
function withGroupStarts(rows) {
  let prevGroup = null;
  return rows.map((row, index) => {
    const groupStart = index > 0 && row.group !== prevGroup;
    prevGroup = row.group;
    if (row.groupStart === groupStart) return row;
    return { ...row, groupStart };
  });
}

/**
 * Header search + typeahead. The input
 * repaints on every keystroke on its own; the ranking, network paging and
 * catalog hydration run on `term`, committed after that paint. Rows are one
 * flat list keyed by card id, so a printing that changes group stays the same
 * `<li>` (FLIP slides it) instead of remounting inside a new group.
 *
 * `hero` is the pokoin.com landing (solid/src/landing/LandingSearch.jsx): the
 * same box, pickers and popup in the large hero field, with a visible Search
 * button. It mounts at idle, so its search-universe warmup waits for the
 * first search intent instead of running with the page.
 */
export default function SearchBox(props) {
  const navigate = useGameNavigate();
  const location = useLocation();
  const activeGame = createMemo(() => {
    location.pathname;
    return game();
  });
  const pokemon = () => isPokemonGame();
  /** The site's print-edition chip, and nothing for a game whose cards are not
   * filed by printing (print-config.js). */
  const printConfig = () => gamePrintConfig(activeGame().id);
  // The Pokémon chip, whatever site the box sits on: the engine below ranks the
  // Pokémon universe, and another TCG names its editions differently.
  const pokemonPrint = () => printLangFor('pokemon');
  const inputId = props.inputId || 'market-search';
  const [intent, setIntent] = createSignal(!props.hero);
  const onIntent = () => {
    setIntent(true);
    loadSuggestEngineOnIntent();
  };
  const [query, setQuery] = createSignal('');
  const [term, setTerm] = createSignal('');
  const [open, setOpen] = createSignal(false);
  const [searchTab, setSearchTab] = createSignal('singles');
  const [activeIndex, setActiveIndex] = createSignal(-1);
  const [pointerHoverId, setPointerHoverId] = createSignal(null);
  const [hoverBox, setHoverBox] = createSignal(null);
  // "View all N": the search page this footer links to, remembered with the tab,
  // chip, title language and text it was asked for, so `footerCount` below can
  // refuse an answer that belongs to another one of those. No page has landed
  // until the request returns; a page that carries no total is no answer either.
  const [hitPage, setHitPage] = createSignal(null);
  const [liveTick, setLiveTick] = createSignal(0);
  const [epoch, setEpoch] = createSignal(0);
  const [shadeTick, setShadeTick] = createSignal(0);
  const [progressivePending, setProgressivePending] = createSignal(false);
  const [sellerHits, setSellerHits] = createSignal([]);
  const [otherGroups, setOtherGroups] = createSignal([]);
  const [otherPending, setOtherPending] = createSignal(false);
  let box;
  let inputEl;
  let list;
  let panel;
  let termTimer = 0;
  let nextTerm = '';
  const [recentTick, setRecentTick] = createSignal(0);

  const catalogTab = () => (searchTab() === 'users' ? 'singles' : searchTab());

  // Personal predictions (interest-profile.js): this visitor's own recent
  // views, read from their device each time the popup opens, under the
  // current print chip. One or two letters search for the name they have
  // been viewing; three or more search for what was typed, as always.
  const [interestTick, setInterestTick] = createSignal(0);
  const interest = createMemo(() => {
    interestTick();
    if (!pokemon()) return null;
    return buildInterestProfile(readInterestEvents('pokemon'), { print: printLang(), eraOf: engine()?.matchTcgEra || null });
  });
  const predicted = createMemo(() => {
    const text = term().trim();
    if (!pokemon() || !text || searchTab() === 'users' || liveReady(text)) return null;
    return predictInterest(text, interest());
  });
  const rawSearchTerm = () => predicted()?.text || term();
  const communityExpansion = createMemo(() => {
    if (searchTab() === 'users') return null;
    const base = String(rawSearchTerm() || '').trim();
    if (!base) return null;
    return expandCommunityQuery(base, activeGame().id);
  });
  const searchTerm = () => (communityExpansion()?.didExpand ? communityExpansion().expanded : rawSearchTerm());
  const recentSearches = createMemo(() => {
    recentTick();
    return readRecentSearches(activeGame().id);
  });
  const [trendingLive, setTrendingLive] = createSignal(peekTrendingSearches(untrack(activeGame).id));
  const refreshTrending = (gameId) => {
    const cached = peekTrendingSearches(gameId);
    if (cached) setTrendingLive(cached);
    fetchTrendingSearches(gameId, { limit: 5 }).then((data) => {
      if (activeGame().id === gameId && data) setTrendingLive(data);
    }).catch(() => {});
  };
  createEffect(() => {
    const gameId = activeGame().id;
    const cached = peekTrendingSearches(gameId);
    setTrendingLive(cached || null);
    if (open()) refreshTrending(gameId);
  });
  const trendingState = createMemo(() => resolveTrendingChips(trendingLive()?.items, activeGame().id, 5));
  const trendingChips = createMemo(() => trendingState().chips);
  const placeholderText = createMemo(() => (
    props.placeholder
    || (props.extensionDesk ? 'Search cards' : tcgSearchPlaceholder(activeGame().id, activeGame().name))
  ));

  createEffect(open, (isOpen) => {
    if (isOpen) {
      setInterestTick((tick) => tick + 1);
      setRecentTick((tick) => tick + 1);
      refreshTrending(activeGame().id);
    }
  });

  // Global `/` focuses the main header searchbar (ignored in inputs & dialogs).
  // Focusing on the next frame (after preventDefault in capture phase) ensures
  // Chromium / CDP never leaks the literal `/` char into the newly focused input.
  if (!props.hero && !props.extensionDesk) {
    onSettled(() => {
      if (typeof document === 'undefined') return undefined;
      let focusTimer = 0;
      const onSlash = (event) => {
        if (!shouldFocusSearchOnSlash(event, document.activeElement)) return;
        if (!inputEl) return;
        event.preventDefault();
        event.stopPropagation();
        onIntent();
        clearTimeout(focusTimer);
        focusTimer = setTimeout(() => {
          if (!inputEl) return;
          inputEl.focus();
          inputEl.select();
          setOpen(true);
        }, 0);
      };
      document.addEventListener('keydown', onSlash, true);
      return () => {
        clearTimeout(focusTimer);
        document.removeEventListener('keydown', onSlash, true);
      };
    });
  }

  // fillSuggest (a landing Popular chip): the whole query, term and all, in one
  // update; the results page it was prewarmed with is applied at once.
  function fillWhole(value) {
    value = String(value || '').slice(0, SEARCH_MAX_CHARS);
    onIntent();
    const text = value.trim();
    nextTerm = value;
    setQuery(value);
    setTerm(value);
    setActiveIndex(-1);
    setOpen(true);
    const hot = takeHotSearchPage(text, searchLang(), searchTab(), printLang());
    if (hot?.data) {
      setHitPage({
        payload: hot.data,
        tab: searchTab(),
        printLang: printLang(),
        lang: searchLang(),
        text,
        gameId: pokemon() ? 'pokemon' : activeGame().id,
      });
    }
  }

  function commitTerm(value) {
    nextTerm = value;
    if (termTimer) return;
    termTimer = afterPaint(() => {
      termTimer = 0;
      setTerm(nextTerm);
      setActiveIndex(-1);
    });
  }

  onSettled(() => subscribeShadeBuckets(() => setShadeTick((n) => n + 1)));

  // The print family the rows are ranked for. It trails the chip by one paint,
  // like `term` trails the input: the click closes the menu and flips the flag
  // in a short task, the old rows stay up, and the re-rank runs after that frame.
  const [rankPrint, setRankPrint] = createSignal(untrack(pokemonPrint));
  createEffect(pokemonPrint, (print) => {
    if (print === untrack(rankPrint)) return undefined;
    let live = true;
    afterPaint(() => {
      if (live) setRankPrint(print);
    });
    return () => {
      live = false;
    };
  });

  // /marketplace/search?q= keeps the box in sync with the results page.
  createEffect(() => [location.pathname, location.search], ([pathname, search]) => {
    if (stripGamePrefix(pathname) !== '/marketplace/search') return;
    const params = new URLSearchParams(search);
    const q = (params.get('q') || '').slice(0, SEARCH_MAX_CHARS);
    if (q) {
      setQuery(q);
      setTerm(q);
    }
    setSearchTab(normalizeSearchTab(params.get('tab')));
  });

  // Language / print-family / tab change refreshes the typed query's universe at once.
  createEffect(() => [searchLang(), printLang(), searchTab(), pokemon(), intent()], ([lang, print, tab, isPokemon, wanted]) => {
    if (!isPokemon || tab === 'users' || !wanted) return;
    const typed = untrack(term).trim();
    // Network-only until the engine is loaded on search intent (no engine eval on mount).
    warmupSearchUniverse({
      lang, printLang: print, query: typed, fetchSearchPage: fetchSearchRecall, force: Boolean(typed), remember: Boolean(untrack(engine)),
    });
  });

  createEffect(() => [engine(), searchLang()], ([live, lang]) => {
    ensureLocalizedNames(live, lang);
  });

  // Progressive network pool (use-progressive-suggest.js): pages of printings for
  // the current generation feed the suggest-live cache; stale pages are dropped.
  let pool = null;
  let clock = null;
  createEffect(
    () => [engine(), searchTerm(), searchLang(), rankPrint(), catalogTab(), pokemon() && searchTab() !== 'users', namesTick()],
    ([live, typed, lang, print, kind, enabled]) => {
      if (!live || !enabled) {
        setProgressivePending(false);
        return undefined;
      }
      pool ||= live.emptyPool();
      clock ||= live.createGenerationClock();
      const text = String(typed || '').trim();
      const scope = live.buildScope({ lang, printLang: print, kind, game: 'pokemon', query: text });
      const decision = live.reuseDecision(pool.query, text, pool.scope, scope);
      const generation = clock.next();
      pool.generation = generation;
      pool.scope = scope;
      pool.query = text;
      if (decision.action === 'reset') pool.rows = [];
      if (!text) {
        setProgressivePending(false);
        setEpoch((value) => value + 1);
        return undefined;
      }
      const controller = new AbortController();
      let stopped = false;
      // One gate per generation: the first page repaints now, later pages of
      // this same search share a trailing repaint.
      const repaint = createRepaintGate({
        delay: SUGGEST_REPAINT_MS,
        bump: () => setEpoch((value) => value + 1),
      });
      setProgressivePending(true);
      (async () => {
        try {
          const ended = await pageUniverse(live, text, {
            lang,
            signal: controller.signal,
            alive: () => !stopped && pool.generation === generation,
            onPage: (page, incoming) => {
              pool.transferred = (pool.transferred || 0) + incoming;
              repaint.page();
            },
          });
          if (ended === 'stale') pool.stale = (pool.stale || 0) + 1;
        } catch (error) {
          if (error?.name === 'AbortError') pool.cancelled = (pool.cancelled || 0) + 1;
        }
      })().finally(() => {
        if (!stopped && pool.generation === generation) {
          repaint.flush();
          setProgressivePending(false);
        }
      });
      return () => {
        stopped = true;
        controller.abort();
        repaint.dispose();
      };
    },
  );

  // Catalog hydration (name / artist / set printings the local resolver points
  // at), and the satellite-game suggest path (no local catalog).
  createEffect(
    () => [engine(), searchTerm().trim(), searchLang(), searchTab(), pokemon(), activeGame().id, pokemon() ? 'all' : printLang()],
    ([live, text, lang, tab, isPokemon, gameId, print]) => {
      if (!text) {
        setOtherPending(false);
        setOtherGroups([]);
        setHitPage(null);
        return undefined;
      }
      const ready = liveReady(text);
      if (isPokemon) {
        if (!ready) {
          setOtherGroups([]);
          setHitPage(null);
          return undefined;
        }
        if (!live) return undefined;
        // An effect's cleanup is the function it returns: onCleanup registered
        // here never runs, so a superseded hydration stayed alive.
        const controller = new AbortController();
        hydrateCatalog(live, text, lang, controller.signal);
        return () => controller.abort();
      }
      if (!ready) {
        setOtherPending(false);
        setOtherGroups([]);
        setHitPage(null);
        return undefined;
      }
      const controller = new AbortController();
      const timer = setTimeout(() => {
        setOtherPending(true);
        // The site's own chip, and 'all' for a game whose editions are not
        // recorded on its rows (print-config.js) — never the Pokémon chip.
        suggestPage(text, { limit: 20, signal: controller.signal, lang, printLang: print, game: gameId })
          .then((data) => {
            const groups = (Array.isArray(data.groups) ? data.groups : [])
              .map((group) => ({ ...group, printings: (group.printings || []).filter((row) => printingMatchesSearchTab(row, tab)) }))
              .filter((group) => group.printings.length > 0);
            if (controller.signal.aborted) return;
            setOtherGroups(groups);
            setActiveIndex(-1);
            // The footer counts the results page, not this popup: these twenty
            // rows are a cap, never that page's universe (search-page-count.js).
            prefetchSearchPage(text, lang, { fetchSearchPage: fetchSearchRecall, signal: controller.signal, tab, printLang: print })
              .then((page) => {
                if (controller.signal.aborted || !page) return;
                setHitPage({ payload: page, tab, printLang: print, lang, text, gameId });
              })
              .catch(() => {});
          })
          .catch((error) => {
            if (error?.name !== 'AbortError') setActiveIndex(-1);
          })
          .finally(() => {
            if (!controller.signal.aborted) setOtherPending(false);
          });
      }, 80);
      return () => {
        controller.abort();
        clearTimeout(timer);
      };
    },
  );

  function hydrateCatalog(live, text, lang, signal) {
    for (const target of catalogTargets(live, text, lang)) {
      hydrateTarget(live, target, lang, { signal })
        .then(() => {
          if (signal?.aborted) return;
          if (liveReady(String(untrack(searchTerm) || '').trim())) setLiveTick((tick) => tick + 1);
        })
        .catch(() => {});
    }
  }

  // Users tab: seller handles, 160 ms after the last keystroke.
  createEffect(() => [open(), term().trim(), searchTab()], ([isOpen, handle, tab]) => {
    if (!isOpen || tab !== 'users' || !liveReady(handle)) {
      setSellerHits([]);
      return undefined;
    }
    let cancelled = false;
    const timer = setTimeout(() => {
      fetchSellerSearchWithAssociates(handle, { limit: 20 })
        .then((data) => {
          if (!cancelled) setSellerHits(Array.isArray(data?.listings) ? data.listings : []);
        })
        .catch(() => {
          if (!cancelled) setSellerHits([]);
        });
    }, 160);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  });

  // "View all N": the search page for this exact query + tab + print family,
  // asked once typing pauses, because that page is what the footer links to.
  // Each keystroke used to fetch a results page (and its recall lookups) for a
  // prefix nobody would open; this is the footer count's ONLY owner — the suggest
  // payload's `count` is an engine candidate estimate, never a results total, and
  // Enter prefetches on its own (goSearch).
  createEffect(() => [open(), searchTerm().trim(), searchTab(), searchLang(), printLang(), pokemon(), namesTick()], ([isOpen, text, tab, lang, print, isPokemon]) => {
    if (!isOpen || !isPokemon || tab === 'users' || !liveReady(text) || text.length < 2) return undefined;
    let cancelled = false;
    const timer = setTimeout(() => {
      prefetchSearchPage(text, lang, { fetchSearchPage: fetchSearchRecall, tab, printLang: print })
        .then((payload) => {
          if (cancelled || !payload) return;
          // A page that answers other text never answers this footer.
          const pageQuery = String(payload.query ?? '').trim();
          if (pageQuery && pageQuery !== text) return;
          setHitPage({ payload, tab, printLang: print, lang, text, gameId: 'pokemon' });
        })
        .catch(() => {});
    }, RESULTS_COUNT_DELAY_MS);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  });

  const visibleGroups = createMemo(() => {
    if (!pokemon()) return otherGroups();
    const live = engine();
    const text = searchTerm();
    if (!live || !live.suggestLiveReady(text) || searchTab() === 'users') return [];
    epoch();
    liveTick();
    namesTick();
    // The visitor's own order on top of the ranking: viewed names first among
    // names that start with the text, their era first within a name.
    const paint = (limit) => live.paintCatalogGroups(text, {
      printLang: rankPrint(), searchLang: searchLang(), kind: catalogTab(), limit,
    });
    return personalPopup(paint, text, interest(), { eraOf: live.matchTcgEra });
  });
  // Read once: the default is off, so a mount with the flag closed never
  // builds the deeper pool or advances a rotate step.
  const rotateOn = suggestRotateEnabled();
  let rotateState = { term: '', headKey: '', step: 0 };
  let rotatePreload = [];
  const flat = createMemo(() => {
    rotatePreload = [];
    const head = flattenSuggestRows(visibleGroups());
    if (!rotateOn || !pokemon() || searchTab() === 'users') return withGroupStarts(head);
    const live = engine();
    const text = searchTerm();
    if (!live || !live.suggestLiveReady(text)) return withGroupStarts(head);
    const paint = (limit) => live.paintCatalogGroups(text, {
      printLang: rankPrint(), searchLang: searchLang(), kind: catalogTab(), limit,
    });
    const deep = flattenSuggestRows(personalPopup(paint, text, interest(), {
      eraOf: live.matchTcgEra,
      limit: SUGGEST_ROTATE_POOL,
      pool: SUGGEST_ROTATE_POOL,
    }));
    const seen = new Set(head.map((row) => row.key));
    const ranked = head.slice();
    for (const row of deep) {
      if (ranked.length >= SUGGEST_ROTATE_POOL) break;
      if (seen.has(row.key)) continue;
      seen.add(row.key);
      ranked.push(row);
    }
    const headKey = ranked.slice(0, SUGGEST_ROTATE_HEAD).map((row) => row.key).join('|');
    rotateState = nextRotateState(rotateState, { term: text.trim(), headKey });
    // Step 0 is today's head, even when the deeper pool is longer than 20.
    const shown = rotateState.step === 0 ? head : rotateTail(ranked, { step: rotateState.step });
    const shownKeys = new Set(shown.map((row) => row.key));
    rotatePreload = rotateTail(ranked, { step: rotateState.step + 1 }).filter((row) => !shownKeys.has(row.key));
    return withGroupStarts(shown);
  });
  // The one frame where `term` trails the input also reads as pending, never as "no match".
  const suggestPending = () => (pokemon() && searchTab() !== 'users'
    ? progressivePending() || !engine() || term() !== query() || rankPrint() !== pokemonPrint()
    : otherPending() || term() !== query());
  // One typing session (suggest-hold.js): once open, the popup stays up and
  // keeps its last rows while the next keystroke's rows are on their way.
  let session = SUGGEST_SESSION_CLOSED;
  const popup = createMemo(() => {
    session = nextSuggestSession(session, {
      open: open(),
      query: query(),
      ready: liveReady(query()) || Boolean(predicted()) || Boolean(communityExpansion()?.didExpand && liveReady(searchTerm())),
      pending: suggestPending(),
      rows: flat(),
      scope: `${searchTab()}|${rankPrint()}|${activeGame().id}`,
      pokemon: pokemon(),
    });
    return session;
  });
  const suggestVisible = () => popup().visible;
  const discoverVisible = () => (
    open()
    && !query().trim()
    && !props.extensionDesk
    && (!props.hero || !pokemon())
    && (recentSearches().length > 0 || trendingChips().length > 0)
  );
  const shownRows = () => popup().rows;
  const activeOption = () => (activeIndex() >= 0 ? shownRows()[activeIndex()] : null);
  const suggestIds = () => (open() ? shownRows().map((row) => String(row.card.id)).join('|') : '');

  // "View all N": the count the results page headlines for the page this footer
  // links to, and only while that page still answers what is on screen. Another
  // tab, chip, title language, site or text is another page, and a number below
  // the rows the visitor is reading contradicts them (search-page-count.js) —
  // then the footer says it has no number instead of a wrong one.
  const footerCount = createMemo(() => {
    const asked = hitPage();
    if (!asked
      || asked.tab !== searchTab()
      || asked.lang !== searchLang()
      || asked.printLang !== printLang()
      || asked.text !== searchTerm().trim()
      || asked.gameId !== (pokemon() ? 'pokemon' : activeGame().id)) {
      return null;
    }
    return searchPageCount({
      payload: asked.payload,
      printLang: asked.printLang,
      gameId: asked.gameId,
      shownRows: shownRows().length,
    });
  });

  // Thumbs + per-card shade buckets for the rows on screen.
  // Rotation may also warm the next tail page; it never preloads the whole pool.
  // Only while the popup is up: `/marketplace/search?q=…` ranks its rows in this
  // same box with no popup, and warming those pictures spends the visit's
  // bandwidth on rows nobody has seen — the results page loads its own tiles.
  createEffect(() => (open() ? flat() : []), (rows) => {
    if (!rows.length) return;
    warmRows(rows, rotatePreload.length ? rows.concat(rotatePreload) : rows);
  });

  // Fit long titles, then FLIP rows to their new slots (same order as React).
  const flip = createSuggestFlip();
  createEffect(() => (suggestVisible() ? suggestIds() : ''), (ids) => {
    if (!ids || !list) return undefined;
    fitSuggestTitles(list);
    flip.update(list);
    let width = list.clientWidth;
    let alive = true;
    const observer = typeof ResizeObserver === 'function'
      ? new ResizeObserver(() => {
        if (!list || list.clientWidth === width) return;
        width = list.clientWidth;
        fitSuggestTitles(list, { reset: true });
      })
      : null;
    observer?.observe(list);
    if (document.fonts && document.fonts.status !== 'loaded') {
      document.fonts.ready.then(() => {
        if (alive && list) fitSuggestTitles(list, { reset: true });
      });
    }
    return () => {
      alive = false;
      observer?.disconnect();
      flip.dispose();
    };
  });

  // Outside mousedown closes the popup (the language toggles are part of the box).
  createEffect(open, (isOpen) => {
    if (!isOpen) {
      setPointerHoverId(null);
      return undefined;
    }
    const onDoc = (event) => {
      const target = event.target;
      if (box && box.contains(target)) return;
      if (typeof target?.closest === 'function' && target.closest('.lang-toggle')) return;
      setOpen(false);
    };
    document.addEventListener('mousedown', onDoc);
    return () => document.removeEventListener('mousedown', onDoc);
  });

  // Hover preview of the pointed / keyboard-active row (desktop pointers only).
  const previewOptionId = () => pointerHoverId() || activeOption()?.optionId || '';
  const hoverCard = () => {
    const id = previewOptionId();
    const row = id ? shownRows().find((item) => item.optionId === id) : null;
    const live = engine();
    return row && !(live && live.isLiveStub(row.card)) ? row.card : null;
  };
  const hoverHero = () => (hoverCard() ? imageSrc(hoverCard(), 'hero') : '');
  const hoverSrc = () => pickSuggestHoverSrc(hoverHero(), hoverCard() ? imageSrc(hoverCard(), 'suggest') : '');
  createEffect(() => [open(), previewOptionId(), hoverSrc(), suggestIds()], ([isOpen, optionId, src]) => {
    if (!isOpen || !optionId || !src) {
      setHoverBox(null);
      return undefined;
    }
    const place = () => {
      if (!suggestHoverAllowed(window.innerWidth, window.matchMedia('(hover: hover)').matches)) {
        setHoverBox(null);
        return;
      }
      const row = document.getElementById(optionId);
      if (!panel || !row) {
        setHoverBox(null);
        return;
      }
      const panelRect = panel.getBoundingClientRect();
      const rowRect = row.getBoundingClientRect();
      const next = suggestHoverBox({
        viewportWidth: window.innerWidth,
        viewportHeight: window.innerHeight,
        panelLeft: panelRect.left,
        panelRight: panelRect.right,
        rowTop: rowRect.top,
        rowHeight: rowRect.height,
      });
      setHoverBox((prev) => (sameSuggestHoverBox(prev, next) ? prev : next));
    };
    place();
    const scroller = panel?.querySelector('.suggest-list');
    window.addEventListener('resize', place);
    scroller?.addEventListener('scroll', place, { passive: true });
    return () => {
      window.removeEventListener('resize', place);
      scroller?.removeEventListener('scroll', place);
    };
  });

  function clearSearch() {
    nextTerm = '';
    setQuery('');
    setTerm('');
    setActiveIndex(-1);
    setHitPage(null);
    setOpen(true);
    inputEl?.focus();
  }

  function runChip(chip) {
    fillWhole(chip);
    inputEl?.focus();
  }

  function goSearch(event) {
    event?.preventDefault?.();
    const next = query().trim();
    setOpen(false);
    props.onNavigate?.();
    if (next) {
      rememberRecentSearch(activeGame().id, next);
      setRecentTick((tick) => tick + 1);
      const expanded = searchTab() === 'users' ? next : expandCommunityQuery(next, activeGame().id).expanded;
      prefetchSearchPage(expanded, searchLang(), { fetchSearchPage: fetchSearchRecall, tab: searchTab(), printLang: printLang() });
    }
    navigateAfterPaint(() => navigate(searchHref(next, searchTab())));
  }

  function pick(card, rank) {
    const live = engine();
    if (live && live.isLiveStub(card)) return;
    const mapped = cardFromAutocomplete(card);
    if (live && live.isLiveStub(mapped)) return;
    const typedBeforePick = query().trim();
    if (typedBeforePick.length >= 2) {
      rememberRecentSearch(activeGame().id, typedBeforePick);
      setRecentTick((tick) => tick + 1);
    }
    setOpen(false);
    setQuery(mapped.name || '');
    track(Action.clickSuggest, mapped, { query: query(), resultRank: rank });
    // Warm the card-page payload so the desk paints themed on arrival.
    warmupCard(mapped, { lang: searchLang() });
    handOffCard(mapped);
    navigateAfterPaint(() => navigate(cardHref(mapped)));
  }

  function onKeyDown(event) {
    if (event.key === 'Escape') {
      if (open()) {
        event.preventDefault();
        setOpen(false);
        setActiveIndex(-1);
      } else if (query().length) {
        event.preventDefault();
        clearSearch();
      }
      return;
    }
    if (!open()) return;
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      setActiveIndex((current) => Math.min(current + 1, shownRows().length - 1));
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      setActiveIndex((current) => Math.max(current - 1, -1));
    } else if (event.key === 'Enter' && activeOption()) {
      event.preventDefault();
      const option = activeOption();
      const live = engine();
      if (live && live.isLiveStub(option.card)) {
        goSearch(event);
        return;
      }
      pick(option.card, activeIndex());
    }
  }

  return (
    <form class={['search', { 'search-hero': props.hero }]} onSubmit={goSearch} role="search" ref={(node) => { box = node; }}>
      <label class="sr-only" for={inputId}>{props.label || 'Search cards'}</label>
      <div class="search-pill">
        <div class="search-lead">
          <GameSelect />
          <LangToggle />
        </div>
        <span
          class={['search-input-wrap', { 'has-value': query().length > 0 }]}
          onPointerEnter={() => {
            loadSuggestEngineOnIntent();
            refreshTrending(activeGame().id);
          }}
        >
          <input
            id={inputId}
            type="search"
            role="combobox"
            ref={(node) => {
              inputEl = node;
              node.addEventListener('suggest-fill', (event) => fillWhole(String(event.detail || '')));
            }}
            value={query()}
            onInput={(event) => {
              onIntent();
              const value = event.currentTarget.value;
              setQuery(value);
              setOpen(true);
              commitTerm(value);
            }}
            onPointerDown={onIntent}
            onFocus={() => {
              setOpen(true);
              onIntent();
            }}
            onKeyDown={onKeyDown}
            placeholder={placeholderText()}
            autocomplete="off"
            maxLength={SEARCH_MAX_CHARS}
            aria-expanded={ariaBool(suggestVisible() || discoverVisible())}
            aria-controls="market-suggest"
            aria-activedescendant={activeOption()?.optionId}
            aria-autocomplete="list"
            aria-busy={ariaBool(suggestVisible() && suggestPending())}
          />
          <span class="search-kbd-hint" aria-hidden="true">
            <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">
              <rect x="2" y="5" width="20" height="14" rx="2.5" />
              <rect x="5.5" y="8.5" width="1.5" height="1.5" rx="0.4" fill="currentColor" stroke="none" />
              <rect x="9" y="8.5" width="1.5" height="1.5" rx="0.4" fill="currentColor" stroke="none" />
              <rect x="13.5" y="8.5" width="1.5" height="1.5" rx="0.4" fill="currentColor" stroke="none" />
              <rect x="17" y="8.5" width="1.5" height="1.5" rx="0.4" fill="currentColor" stroke="none" />
              <rect x="5.5" y="12" width="1.5" height="1.5" rx="0.4" fill="currentColor" stroke="none" />
              <rect x="9" y="12" width="1.5" height="1.5" rx="0.4" fill="currentColor" stroke="none" />
              <rect x="13.5" y="12" width="1.5" height="1.5" rx="0.4" fill="currentColor" stroke="none" />
              <rect x="17" y="12" width="1.5" height="1.5" rx="0.4" fill="currentColor" stroke="none" />
              <path d="M8 15.8h8" />
            </svg>
          </span>
          <Show when={query().length > 0}>
            <button
              type="button"
              class="search-clear"
              aria-label="Clear search"
              title="Clear search (Esc)"
              onClick={clearSearch}
            >
              <svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                <path d="M4 4l8 8M12 4l-8 8" />
              </svg>
            </button>
          </Show>
        </span>
        <Show when={printConfig()}><PrintLangToggle gameId={activeGame().id} /></Show>
        <button class={props.hero ? 'search-go' : 'sr-only'} type="submit" tabindex={props.hero ? undefined : -1} aria-label="Search">Search</button>
      </div>
      <Show when={discoverVisible()}>
        <div class="suggest suggest-discover" id="market-suggest" role="region" aria-label={`Quick ${activeGame().name} searches`}>
          <Show when={recentSearches().length > 0}>
            <div class="suggest-discover-group">
              <div class="suggest-discover-head">
                <span>Recent in {activeGame().name}</span>
                <button
                  type="button"
                  class="suggest-discover-clear"
                  onClick={() => {
                    clearRecentSearches(activeGame().id);
                    setRecentTick((tick) => tick + 1);
                  }}
                >
                  Clear
                </button>
              </div>
              <div class="suggest-chips">
                <For each={recentSearches()}>
                  {(entry) => (
                    <button type="button" class="suggest-chip is-recent" onClick={() => runChip(entry)}>
                      {entry}
                    </button>
                  )}
                </For>
              </div>
            </div>
          </Show>
          <Show when={trendingChips().length > 0}>
            <div class="suggest-discover-group">
              <div class="suggest-discover-head">
                <span>Trending in {activeGame().name}</span>
                <Show when={trendingState().hasLive}>
                  <span class="suggest-discover-meta">{trendingState().hasDaily ? 'Today' : 'This week'}</span>
                </Show>
              </div>
              <div class="suggest-chips">
                <For each={trendingChips()}>
                  {(chip) => (
                    <button type="button" class="suggest-chip" onClick={() => runChip(chip.query)}>
                      {chip.query}
                    </button>
                  )}
                </For>
              </div>
            </div>
          </Show>
        </div>
      </Show>
      <Show when={suggestVisible()}>
        <div
          class="suggest"
          id="market-suggest"
          ref={(node) => { panel = node; }}
          onMouseLeave={() => setPointerHoverId(null)}
        >
          <Show when={pokemon()}>
            <SearchTabs value={searchTab()} onChange={(tab) => { setSearchTab(tab); setActiveIndex(-1); }} ariaLabel="Search type" />
          </Show>
          <Show
            when={searchTab() !== 'users'}
            fallback={(
              <ul class="suggest-list" role="listbox" aria-label="Seller suggestions">
                <Show
                  when={sellerHits().length}
                  fallback={<li class="suggest-empty">No sellers match “{query().trim()}”.</li>}
                >
                  <For each={uniqueSellers(sellerHits(), query().trim())}>
                    {(seller) => (
                      <li>
                        <button
                          type="button"
                          class="suggest-user"
                          onClick={() => {
                            setOpen(false);
                            navigateAfterPaint(() => navigate(sellerHref({ sellerName: seller.username })));
                          }}
                        >
                          <span class="suggest-user-mark" aria-hidden="true">{seller.name.slice(0, 1).toUpperCase()}</span>
                          <span class="suggest-copy">
                            <strong>{seller.name}</strong>
                            <Show when={seller.associateRole}>
                              <span class={`suggest-user-associate-badge is-${seller.associateRole}`}>{associateRoleLabel(seller.associateRole)}</span>
                            </Show>
                            <Show when={seller.count}>
                              <em>{seller.count} listing{seller.count === 1 ? '' : 's'}</em>
                            </Show>
                          </span>
                        </button>
                      </li>
                    )}
                  </For>
                </Show>
              </ul>
            )}
          >
            <Show when={predicted()}>
              {(guess) => (
                <p class="suggest-hint">
                  Because you viewed <strong>{guess().text}</strong>
                </p>
              )}
            </Show>
            <Show when={communityExpansion()?.didExpand}>
              <p class="suggest-hint suggest-alias-hint">
                Community match: <strong>{formatExpansionSummary(communityExpansion().matches)}</strong>
              </p>
            </Show>
            <ul class="suggest-list" role="listbox" aria-label="Card suggestions" ref={(node) => { list = node; }}>
              <Show
                when={shownRows().length}
                fallback={(
                  <li class="suggest-empty">
                    {suggestPending()
                      ? 'Searching…'
                      : searchTab() === 'product'
                        ? `No products match “${query().trim()}”.`
                        : `No singles match “${query().trim()}”.`}
                  </li>
                )}
              >
                <For each={shownRows()} keyed={(row) => row.key}>
                  {(row, index) => (
                    <SuggestRow
                      pokemon={pokemon()}
                      printing={row().printing}
                      groupName={row().groupName}
                      groupStart={row().groupStart}
                      index={index()}
                      activeId={activeOption()?.optionId}
                      shadeTick={shadeTick()}
                      live={engine()}
                      onHover={setPointerHoverId}
                      onPick={pick}
                    />
                  )}
                </For>
              </Show>
            </ul>
          </Show>
          <Show when={query().trim().length >= 2 && searchTab() !== 'users'}>
            <button class="suggest-all" type="submit">
              {footerCount() !== null
                ? `View all ${footerCount().toLocaleString('en-US')} results`
                : `View all results for “${query().trim()}”`}
            </button>
          </Show>
        </div>
      </Show>
      <Show when={open() && hoverSrc() && hoverBox()}>
        <Portal mount={document.body}>
          <div
            class="suggest-hover"
            style={{
              left: `${hoverBox().left}px`,
              top: `${hoverBox().top}px`,
              width: `${hoverBox().width}px`,
              height: `${hoverBox().height}px`,
            }}
            aria-hidden="true"
          >
            <CardArt src={hoverSrc()} full={Boolean(hoverHero())} langScans={hoverCard()?.langScans} alt="" />
          </div>
        </Portal>
      </Show>
    </form>
  );
}

/** One printing row of the popup (same markup as the React row). */
function SuggestRow(props) {
  // Derived once per printing change: each read below used to re-run the
  // card mapping, image URL and era matching for every attribute that used it.
  const card = createMemo(() => cardOf(props.printing));
  const identity = createMemo(() => printingIdentity(card()));
  const englishName = createMemo(() => suggestCardName(card(), props.groupName));
  const artLayout = createMemo(() => (props.pokemon ? resolveArtLayout({ ...card(), name: englishName() }) : 'window'));
  const landscapePrint = () => artLayout() === 'landscape';
  const number = createMemo(() => clipSuggestCollector(identity().number));
  const oversized = createMemo(() => isOversizedCard(card()));
  const translation = createMemo(() => suggestTranslatedLine(card(), englishName(), number()));
  const optionId = () => `suggest-${card().id}`;
  const active = () => props.activeId === optionId();
  const thumb = createMemo(() => thumbOf(card()));
  const printFlag = createMemo(() => {
    const bucket = rowPrintBucket(card());
    return printFlagFromNationality(bucket === 'unknown' ? '' : bucket);
  }, {
    equals: (prev, next) => prev?.code === next?.code && prev?.label === next?.label,
  });
  const live = createMemo(() => Boolean(props.live && (props.live.isLiveStub(card()) || props.live.isLiveStub(props.printing))));
  const fullArt = createMemo(() => Boolean(props.pokemon) && isMonoFullArt({ ...card(), name: englishName() }));
  const rowTheme = createMemo(() => {
    void props.shadeTick;
    const special = rarityRowTheme(card());
    if (special) return special;
    // Full Art: its own mono background colour, sampled from the thumb margins.
    const mono = fullArt() ? fullArtRowTheme(peekFullArtShade(card().id)) : null;
    if (mono) return mono;
    const delta = prefersArtworkDelta(card()) ? deskTheme(card()) : null;
    if (delta) return { kind: 'delta', shade: delta.surface, raised: delta.surfaceRaised };
    return null;
  });
  const rowStyle = () => {
    const theme = rowTheme();
    if (theme?.stops) return { '--suggest-fa-a': theme.stops[0], '--suggest-fa-b': theme.stops[1], '--suggest-fa-c': theme.stops[2] };
    return theme?.shade ? { '--suggest-shade': theme.shade, '--suggest-shade-raised': theme.raised } : undefined;
  };
  const thumbLoading = () => (props.index >= SUGGEST_THUMB_EAGER ? 'lazy' : undefined);
  const thumbPriority = () => (props.index < SUGGEST_THUMB_HIGH ? 'high' : 'low');
  const choose = () => {
    if (!live()) props.onPick(card(), props.index);
  };
  return (
    <Show when={card().id}>
      <li
        class={{ 'is-group-start': props.groupStart }}
        data-suggest-id={card().id}
        role="option"
        id={optionId()}
        aria-selected={ariaBool(active())}
        aria-disabled={live() || undefined}
        onMouseEnter={() => {
          if (live()) return;
          props.onHover(optionId());
          const hero = imageSrc(card(), 'hero');
          if (hero) {
            const preload = new Image();
            preload.src = hero;
          }
        }}
      >
        <div
          class={['suggest-row', {
            'is-active': active(),
            'is-shaded': Boolean(rowTheme()?.shade),
            'is-rainbow': rowTheme()?.kind === 'rainbow',
            'is-gold': rowTheme()?.kind === 'gold',
            'is-ghost': rowTheme()?.kind === 'ghost',
            'is-fullart': rowTheme()?.kind === 'fullart',
          }]}
          style={rowStyle()}
        >
          <button type="button" class="suggest-main" onClick={choose}>
            <span class="suggest-set" aria-hidden="true">
              <span class="set-shortcut is-on">
                <ExpansionMark
                  setName={identity().set}
                  number={card().number || card().card_number}
                  cardId={card().id}
                  symbolUrl={card().expansionSymbolUrl}
                />
              </span>
            </span>
            <Show when={thumb()} fallback={<span class="suggest-ph" />}>
              <CardArt src={thumb()} langScans={card().langScans} alt="" loading={thumbLoading()} fetchPriority={thumbPriority()} dragCard={live() ? undefined : card()} />
            </Show>
            <span class="suggest-copy">
              <span class="suggest-number">{number()}</span>
              <span class="suggest-copy-text">
                <strong>
                  {englishName()}
                  <Show when={oversized()}><span class="suggest-oversized">Oversized</span></Show>
                  <Show when={number()}><span class="suggest-num-phone"> - {number()}</span></Show>
                </strong>
                <Show when={translation()}><span class="suggest-translated">{translation()}</span></Show>
                <Show when={identity().suggestExpansionShort}>
                  <em title={identity().suggestExpansion}>{identity().suggestExpansionShort}</em>
                </Show>
              </span>
            </span>
          </button>
          <Show when={props.pokemon && (thumb() || printFlag())}>
            <div class="suggest-art-cluster">
              <Show when={printFlag()}>
                <span class="suggest-print-flag">
                  <img src={flagSrc(printFlag().code)} alt="" width="40" height="40" />
                  <span class="sr-only">{printFlag().label}</span>
                </span>
              </Show>
              <Show when={thumb()}>
                <button
                  type="button"
                  class={['suggest-art', { 'is-landscape': landscapePrint() }]}
                  tabindex="-1"
                  aria-hidden="true"
                  onClick={choose}
                >
                  <CardArt
                    src={thumb()}
                    card={card()}
                    dragCard={live() ? undefined : card()}
                    cut={!landscapePrint()}
                    cutSurface="suggest"
                    loading={thumbLoading()}
                    fetchPriority={thumbPriority()}
                  />
                </button>
              </Show>
            </div>
          </Show>
        </div>
      </li>
    </Show>
  );
}
