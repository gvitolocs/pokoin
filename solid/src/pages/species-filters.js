/**
 * Pure state rules for the species desk's filter bar (PokemonHub.jsx), so
 * `node --test` can exercise the bar without rendering the page.
 *
 * Relative import, not `@market`: node --test loads this module without Vite's alias.
 */
import { trendFromCard } from '../../../market/src/tile-quote.js';

/** The bar's rest state: what the page showed before any control moved. */
export const SPECIES_DEFAULTS = {
  query: '',
  type: 'singles',
  rarity: '',
  setName: '',
  sort: 'pokedex',
  print: 'all',
};

/** True when any control is off the rest state (drives the Clear link and the count line). */
export function speciesFiltersOn(view) {
  return view.type !== SPECIES_DEFAULTS.type
    || Boolean(view.rarity)
    || Boolean(view.setName)
    || view.sort !== SPECIES_DEFAULTS.sort
    || view.print !== SPECIES_DEFAULTS.print
    || Boolean(String(view.query || '').trim());
}

/** The count line's tail, spelled like the artist desk's. */
export function speciesSortNote(sort) {
  return sort === SPECIES_DEFAULTS.sort ? ' · Sorted by Pokédex' : '';
}

/** The bar's "All prints" is its own pick; filterSearchCards expects no print code for it. */
export function speciesPrintFilter(print) {
  return print === SPECIES_DEFAULTS.print ? '' : print;
}

/**
 * True when at least one row carries the value a tile's change badge would show,
 * so the "Biggest price change" entry has something to order.
 */
export function speciesOffersMovers(cards) {
  return (cards || []).some((card) => trendFromCard(card) != null);
}
