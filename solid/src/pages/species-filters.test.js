import assert from 'node:assert/strict';
import test from 'node:test';
import {
  SPECIES_DEFAULTS,
  speciesFiltersOn,
  speciesOffersMovers,
  speciesPrintFilter,
  speciesSortNote,
} from './species-filters.js';

const evidence = { trendFacet: '1d:NM:EN', trendRecentDays: 1, trendBaselineDays: 1 };

test('the rest state marks no filters on and every control flips it', () => {
  assert.equal(speciesFiltersOn(SPECIES_DEFAULTS), false);
  assert.equal(speciesFiltersOn({ ...SPECIES_DEFAULTS, type: 'all' }), true);
  assert.equal(speciesFiltersOn({ ...SPECIES_DEFAULTS, rarity: 'Ultra Rare' }), true);
  assert.equal(speciesFiltersOn({ ...SPECIES_DEFAULTS, setName: 'Base Set' }), true);
  assert.equal(speciesFiltersOn({ ...SPECIES_DEFAULTS, sort: 'movers' }), true);
  assert.equal(speciesFiltersOn({ ...SPECIES_DEFAULTS, print: 'japanese' }), true);
  assert.equal(speciesFiltersOn({ ...SPECIES_DEFAULTS, query: ' ex' }), true);
  // Whitespace is not a search.
  assert.equal(speciesFiltersOn({ ...SPECIES_DEFAULTS, query: '   ' }), false);
});

test('the count note names Pokédex order only while it is the picked sort', () => {
  assert.equal(speciesSortNote('pokedex'), ' · Sorted by Pokédex');
  assert.equal(speciesSortNote('movers'), '');
});

test('"All prints" asks filterSearchCards for no print code, a region for its own', () => {
  assert.equal(speciesPrintFilter('all'), '');
  assert.equal(speciesPrintFilter('western'), 'western');
});

test('the movers entry appears only once a row carries the badge value', () => {
  assert.equal(speciesOffersMovers([{ trendPct: -12, ...evidence }]), true);
  // A number the tile badge would never show is no value: zero, or no evidence.
  assert.equal(speciesOffersMovers([{ trendPct: 0, ...evidence }, { trendPct: 50 }]), false);
  assert.equal(speciesOffersMovers([]), false);
  assert.equal(speciesOffersMovers(null), false);
});
