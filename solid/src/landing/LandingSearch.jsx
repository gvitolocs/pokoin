import { onCleanup } from 'solid-js';
import { createRouter, useLocation } from '@solidjs/router';
import '@market/art-cut.css';
import '@market/search-box.css';
import { game, isPokemonGame, setGamePathSource } from '@market/game.js';
import { tcgSearchPlaceholder } from '@market/tcg-search-enhance.js';
import SearchBox, { fillSuggest, loadSuggestEngine, suggestPage } from '../components/SearchBox.jsx';
import { printLang, searchLang } from '../stores/locale.js';
import { landingHistory } from './landing-history.js';

export { fillSuggest };

/** The Popular chips are Pokémon names: warm them only while the box searches Pokémon. */
export function popularWarmable() {
  return isPokemonGame();
}

/** One first page, nothing more: see `warmPopular`. */
const CHIP_WARM_LIMIT = 20;

/**
 * Run a Popular chip's query ahead of the click, for the box's language and
 * print family.
 *
 * One lightweight first-page suggest call and nothing else. Paging the whole
 * universe (`offset=50, 150, …`) and the results page for a chip most visitors
 * never tap turned a landing load into a dozen requests; the popup pages the rest
 * on demand once the box is actually open.
 */
export async function warmPopular(query) {
  const q = String(query || '').trim();
  if (!q) return undefined;
  const lang = searchLang();
  const live = await loadSuggestEngine();
  const page = await suggestPage(q, {
    limit: CHIP_WARM_LIMIT,
    lang,
    printLang: printLang(),
    hydrate: true,
  });
  live.rememberSuggestGroups(page?.groups, { searchLang: lang });
  return page;
}

/**
 * The hero search is the marketplace header's SearchBox: same game picker,
 * title-language and print-family pickers, popup, ranking and search URL.
 * Its router only tracks which game's marketplace home the box is on
 * (landing-history.js); links on the landing stay plain links.
 */
const Router = createRouter({
  routes: [{ path: '*any', component: () => null }],
  history: landingHistory(),
  explicitLinks: true,
});

function HeroSearch() {
  const location = useLocation();
  // game() and every catalog request follow the picked game, as in App.jsx.
  setGamePathSource(() => location.pathname);
  onCleanup(() => setGamePathSource(null));
  // A phone field is narrow beside the three pickers: name the game only.
  const narrow = window.matchMedia('(max-width: 720px)').matches;
  return (
    <SearchBox
      hero
      inputId="hero-q"
      label={`Search ${game().name} cards`}
      placeholder={narrow ? `Search ${game().name}…` : tcgSearchPlaceholder(game().id, game().name)}
    />
  );
}

export default function LandingSearch() {
  return <Router>{() => <HeroSearch />}</Router>;
}
