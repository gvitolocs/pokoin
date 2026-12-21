import { createEffect, createMemo, createSignal, onSettled } from 'solid-js';
import {
  fetchArtist,
  fetchExpansionCards,
  fetchNamePrintings,
  imageSrc,
} from '@market/api.js';
import { compactQuery } from '@market/compact-query.js';
import { game, knownGameId } from '@market/game.js';
import { printingMatchesSearchTab } from '@market/search-kind.js';
import { collectPrintingThumbUrls, preloadSuggestThumbs } from '@market/suggest-images.js';
import { suggestLiveReady } from '@market/suggest-live.js';
import { warmupSuggestRankWorkers } from '@market/suggest-rank-runtime.js';
import { createRepaintGate, SUGGEST_REPAINT_MS } from '@market/suggest-repaint.js';
import { loadSuggestEngine, suggestPage } from '../components/SearchBox.jsx';
import { printLang, searchLang } from '../stores/locale.js';
import { filterSatelliteRows } from './live-suggest-filter.js';

/**
 * Same typeahead engine as the header search bar (SearchBox.jsx), as a flat
 * list of pickable printings: shares `suggestPage` (60s response memo),
 * `recallChunkBudget` + `createRepaintGate`, `suggestLiveReady` threshold,
 * 80 ms satellite debounce, and instant client-side refinement while typing so
 * keystrokes never blank or queue up uncancelled fetches.
 * docs/TYPEAHEAD.md
 */

const SATELLITE_DEBOUNCE_MS = 80;

function suggestThumbSrc(card) {
  try {
    return imageSrc(card, 'suggest');
  } catch (_) {
    return '';
  }
}

function flattenPickable(groups, isLiveStub, gameId = 'pokemon') {
  const rows = [];
  for (const group of groups || []) {
    for (const printing of group.printings || []) {
      if (isLiveStub && isLiveStub(printing)) continue;
      const card = {
        id: String(printing.card_id || printing.id || ''),
        name: printing.name || group.name || '',
        set: printing.set_name || printing.set || '',
        number: printing.collector_number || printing.number || '',
        image: printing.image || printing.cdn_image_url || printing.image_url || '',
        symbolUrl: printing.expansionSymbolUrl || printing.expansion_symbol_url || printing.symbolImageUrl || '',
        nationality: printing.nationality || '',
        expansion_nationality: printing.expansion_nationality || printing.expansionNationality || '',
        game: gameId,
      };
      if (!card.id) continue;
      rows.push({
        id: card.id,
        name: card.name,
        set: card.set,
        number: card.number,
        image: suggestThumbSrc(card),
        symbolUrl: card.symbolUrl,
        nationality: card.nationality,
        expansion_nationality: card.expansion_nationality,
        game: gameId,
      });
    }
  }
  return rows;
}

/** Reactive flat list of pickable printings for a reactive `query` accessor. */
export function createLiveSuggest(query, { kind = 'singles', limit = 20, game: gameSource = null } = {}) {
  const [engine, setEngine] = createSignal(null);
  const [liveTick, setLiveTick] = createSignal(0);
  const [epoch, setEpoch] = createSignal(0);
  const [namesTick, setNamesTick] = createSignal(0);
  const [satelliteState, setSatelliteState] = createSignal({ game: '', query: '', rows: [] });
  /** A satellite page is asked for but not landed: the rows on screen are stale. */
  const [satellitePending, setSatellitePending] = createSignal(false);
  const activeGame = () => {
    const raw = typeof gameSource === 'function' ? gameSource() : gameSource;
    return knownGameId(raw) || game().id;
  };
  const pokemon = () => activeGame() === 'pokemon';
  const liveReady = (text) => {
    const live = engine();
    return live ? live.suggestLiveReady(text) : suggestLiveReady(text);
  };
  let current = '';

  onSettled(() => {
    warmupSuggestRankWorkers();
    let live = true;
    loadSuggestEngine().then((mod) => {
      if (live) setEngine(() => mod);
    }).catch(() => {});
    return () => {
      live = false;
    };
  });

  const bump = () => {
    if (liveReady(String(current || '').trim())) setLiveTick((tick) => tick + 1);
  };

  // Localized card names for the search language (`evoli` → Eevee), a lazy chunk.
  createEffect(() => [engine(), searchLang()], ([live, lang]) => {
    if (!live || live.localizedNamesReady(lang)) return;
    live.loadLocalizedNames(lang).then((ok) => {
      if (ok) setNamesTick((tick) => tick + 1);
    });
  });

  // Progressive network pool: exact same memoized paging & repaint gate as SearchBox.jsx.
  let pool = null;
  let clock = null;
  createEffect(
    () => [engine(), String(query() || '').trim(), searchLang(), printLang(), pokemon(), namesTick()],
    ([live, term, lang, print, isPokemon]) => {
      if (!live || !isPokemon) return undefined;
      pool ||= live.emptyPool();
      clock ||= live.createGenerationClock();
      const scope = live.buildScope({ lang, printLang: print, kind, game: 'pokemon', query: term });
      const decision = live.reuseDecision(pool.query, term, pool.scope, scope);
      const generation = clock.next();
      pool.generation = generation;
      pool.scope = scope;
      pool.query = term;
      if (decision.action === 'reset') pool.rows = [];
      if (!term) {
        setEpoch((value) => value + 1);
        return undefined;
      }
      const controller = new AbortController();
      let stopped = false;
      const repaint = createRepaintGate({
        delay: SUGGEST_REPAINT_MS,
        bump: () => setEpoch((value) => value + 1),
      });
      (async () => {
        for (const lookup of live.catalogRecall(term, { lang })) {
          if (stopped || pool.generation !== generation) return;
          let offset = 0;
          let chunks = 0;
          let fetched = 0;
          const compactLength = compactQuery(lookup).length;
          const budget = live.recallChunkBudget(term, lookup);
          while (!stopped && pool.generation === generation) {
            const size = live.chunkSize(chunks);
            let page;
            try {
              page = await suggestPage(lookup, {
                // api.js always pages with print_language=all and narrows locally,
                // so the print chip must not split these memo keys.
                limit: size, offset, progressive: true, hydrate: true, signal: controller.signal, lang, game: 'pokemon',
              });
            } catch (_) {
              return;
            }
            if (stopped || pool.generation !== generation) return;
            live.rememberSuggestGroups(page?.groups, { searchLang: lang });
            const incoming = (page?.groups || []).reduce((sum, group) => sum + (group.printings || []).length, 0);
            repaint.page();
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
      })().finally(() => {
        if (!stopped && pool.generation === generation) repaint.flush();
      });
      return () => {
        stopped = true;
        controller.abort();
        repaint.dispose();
      };
    },
  );

  // Catalog hydration (name / artist / set printings the resolver points at),
  // and the satellite-game suggest path (memoized + 80 ms debounce, matching SearchBox.jsx).
  createEffect(
    () => [engine(), String(query() || '').trim(), searchLang(), activeGame()],
    ([live, term, lang, targetGame]) => {
      current = term;
      if (targetGame === 'pokemon') {
        if (!live || !term || !liveReady(term)) return undefined;
        const controller = new AbortController();
        const resolved = live.resolveSuggestQuery(term);
        const targets = [];
        const prefixName = live.earlySetPrefixName(term, { lang });
        if (prefixName) targets.push({ key: `prefix-name:${lang}:${prefixName}`, kind: 'name', name: prefixName });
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
        const intent = live.catalogIntent(term);
        const legacyKey = live.catalogCacheKey(intent);
        if (legacyKey && intent.slug) targets.push({ key: legacyKey, kind: intent.kind, slug: intent.slug });
        const seen = new Set();
        const remember = (target, cards, groups) => {
          if (controller.signal.aborted) return;
          live.rememberPrintings(target.key, cards);
          if (groups) live.rememberSuggestGroups(groups);
          preloadSuggestThumbs(collectPrintingThumbUrls(live.groupsFromCards(cards), suggestThumbSrc));
          bump();
        };
        for (const target of targets) {
          if (seen.has(target.key) || live.cachedPrintings(target.key).length) continue;
          seen.add(target.key);
          if (target.kind === 'name') {
            fetchNamePrintings(target.name, { lang, signal: controller.signal }).then((cards) => remember(target, cards)).catch(() => {});
          } else if (target.kind === 'artist') {
            fetchArtist(target.slug, { limit: 80, signal: controller.signal })
              .then((data) => {
                const cards = live.cardsWithCatalogArtist(data);
                remember(target, cards, live.groupsFromCards(cards));
              })
              .catch(() => {});
          } else {
            // Later set pages contribute candidates to the same scorer.
            fetchExpansionCards({ slug: target.slug })
              .then((data) => {
                const cards = data?.cards || [];
                remember(target, cards, live.groupsFromCards(cards));
              })
              .catch(() => {});
          }
        }
        return () => controller.abort();
      }
      if (!term || !liveReady(term)) {
        setSatellitePending(false);
        setSatelliteState({ game: targetGame, query: '', rows: [] });
        return undefined;
      }
      // Clear stale rows only when switching TCGs; keep prior results while narrowing.
      setSatelliteState((prev) => (prev.game === targetGame ? prev : { game: targetGame, query: '', rows: [] }));
      const controller = new AbortController();
      // From this keystroke until its page lands (debounce included), the rows
      // held are the ones before it: the memo must not treat them as final.
      setSatellitePending(true);
      const timer = setTimeout(() => {
        suggestPage(term, { limit, signal: controller.signal, lang, printLang: 'all', game: targetGame })
          .then((data) => {
            if (controller.signal.aborted) return;
            const groups = (Array.isArray(data?.groups) ? data.groups : [])
              .map((group) => ({
                ...group,
                printings: (group.printings || []).filter((row) => printingMatchesSearchTab(row, kind)),
              }))
              .filter((group) => group.printings.length > 0);
            preloadSuggestThumbs(collectPrintingThumbUrls(groups, suggestThumbSrc));
            setSatelliteState({
              game: targetGame,
              query: term,
              rows: flattenPickable(groups, null, targetGame),
            });
            setSatellitePending(false);
          })
          .catch(() => {
            if (!controller.signal.aborted) setSatellitePending(false);
          });
      }, SATELLITE_DEBOUNCE_MS);
      return () => {
        setSatellitePending(false);
        controller.abort();
        clearTimeout(timer);
      };
    },
  );

  return createMemo(() => {
    const targetGame = activeGame();
    const term = String(query() || '').trim();
    if (targetGame !== 'pokemon') {
      if (!term || !liveReady(term)) return [];
      const state = satelliteState();
      if (state.game !== targetGame || !state.rows.length) return [];
      if (state.query === term) return state.rows.slice(0, limit);
      const narrowed = filterSatelliteRows(state.rows, term);
      // Narrowing that finds nothing while this exact text's page is still on its
      // way is the client filter's limit, not an answer: the rows already held
      // beat a popup that blanks out and refills a moment later.
      if (!narrowed.length && satellitePending()) return state.rows.slice(0, limit);
      return narrowed.slice(0, limit);
    }
    const live = engine();
    liveTick();
    epoch();
    namesTick();
    if (!live || !live.suggestLiveReady(term)) return [];
    const groups = live.paintCatalogGroups(term, { printLang: printLang(), searchLang: searchLang(), kind, limit });
    return flattenPickable(groups, live.isLiveStub, 'pokemon').slice(0, limit);
  });
}
