import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';

const toolbar = readFileSync(new URL('./SearchToolbar.jsx', import.meta.url), 'utf8');
const species = readFileSync(new URL('../pages/PokemonHub.jsx', import.meta.url), 'utf8');
const artist = readFileSync(new URL('../pages/Artist.jsx', import.meta.url), 'utf8');
const search = readFileSync(new URL('../pages/Search.jsx', import.meta.url), 'utf8');

test('the sort menu offers "Biggest price change" only to pages that pass showMovers', () => {
  assert.match(
    toolbar,
    /\.\.\.\(props\.showMovers \? \[\{ value: 'movers', label: 'Biggest price change', icon: 'movers' \}\] : \[\]\)/,
  );
});

test('the species desk offers the movers entry from its loaded rows', () => {
  assert.match(species, /const offersMovers = createMemo\(\(\) => speciesOffersMovers\(cards\(\)\)\);/);
  assert.match(species, /showMovers=\{offersMovers\(\)\}/);
});

test('the artist album and the paginated search desk never offer it', () => {
  assert.doesNotMatch(artist, /showMovers/);
  assert.doesNotMatch(search, /showMovers/);
});

test('the species bar filters and counts on the whole snapshot, like the artist desk', () => {
  assert.match(species, /<SearchToolbar[\s\S]*?filtersOn=\{filtersOn\(\)\}[\s\S]*?onClear=\{clearFilters\}/);
  assert.match(species, /<Match when=\{ready\(\) && filtersOn\(\)\}>\s*\n\s*<strong>\{shown\(\)\.length\}<\/strong> matching/);
  assert.match(species, /const shown = createMemo\(\(\) => filterSearchCards\(cards\(\) \|\| \[\], \{/);
  assert.match(species, /No cards match those filters[\s\S]*?onClick=\{clearFilters\}>Clear filters/);
});

test('the Pokédex sort option uses the high-contrast Pokédex mark, not the black game mask', () => {
  assert.match(
    toolbar,
    /\{ value: 'pokedex', label: 'Pokédex', iconSrc: publicAssetSrc\('brand\/pokedex\.svg'\) \}/,
  );
  assert.doesNotMatch(toolbar, /games\/pokemon\.svg/);
});
