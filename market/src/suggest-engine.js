/**
 * The typeahead engine (ranker + 10k-name catalog + set/artist pools + resolver +
 * progressive pool) as ONE lazy chunk: the header loads it on search intent, not
 * with the first paint (suggest-engine-loader.js). This is the only engine
 * facade — a second one beside it would give the same modules two chunk graphs
 * and the browser would download the ranker twice.
 */
export {
  cachedPrintings,
  isLiveStub,
  paintCatalogGroups,
  rememberPrintings,
  rememberSuggestGroups,
  suggestLiveReady,
} from './suggest-live.js';
export { cardsWithCatalogArtist, catalogCacheKey, catalogIntent, groupsFromCards } from './suggest-catalog.js';
export { resolveSuggestQuery } from './suggest-resolve.js';
export { loadLocalizedNames, localizedNamesReady } from './localized-names.js';
// Era of an expansion title, for the visitor's era taste (interest-profile.js).
export { matchTcgEra } from './tcg-eras.js';
export { earlySetPrefixName } from './search-score.js';
export {
  buildScope,
  catalogRecall,
  chunkSize,
  createGenerationClock,
  emptyPool,
  recallChunkBudget,
  reuseDecision,
  FIRST_CHUNK,
  MAX_CHUNKS,
  SAFETY_BUDGET,
} from './suggest-pool.js';
