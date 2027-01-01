import { lazy } from 'solid-js';
import RedirectTo from '../pages/RedirectTo.jsx';
import { stripGamePrefix } from '@market/game.js';

/**
 * Public browse pages: catalog hubs, set desks, artists, product aisles, shops,
 * the competitive snapshot, the site map and the static site pages. Same URLs
 * as the React app; every page is its own chunk.
 */
const Sets = lazy(() => import('../pages/Sets.jsx'));
const Era = lazy(() => import('../pages/Era.jsx'));
const Expansion = lazy(() => import('../pages/Expansion.jsx'));
const PokemonHub = lazy(() => import('../pages/PokemonHub.jsx'));
const RarityHub = lazy(() => import('../pages/RarityHub.jsx'));
const LanguageHub = lazy(() => import('../pages/LanguageHub.jsx'));
const Guides = lazy(() => import('../pages/Guides.jsx'));
const Products = lazy(() => import('../pages/Products.jsx'));
const Watchlist = lazy(() => import('../pages/Watchlist.jsx'));
const Artist = lazy(() => import('../pages/Artist.jsx'));
const Seller = lazy(() => import('../pages/Seller.jsx'));
const Site = lazy(() => import('../pages/Site.jsx'));
const SiteMap = lazy(() => import('../pages/SiteMap.jsx'));
const Competitive = lazy(() => import('../pages/Competitive.jsx'));
const CompetitiveTournaments = lazy(() => import('../pages/CompetitiveTournaments.jsx'));
const CompetitiveDecks = lazy(() => import('../pages/CompetitiveDecks.jsx'));
const CompetitiveDecklist = lazy(() => import('../pages/CompetitiveDecklist.jsx'));
const CompetitiveDecklistSell = lazy(() => import('../pages/CompetitiveDecklistSell.jsx'));
const CompetitivePlayers = lazy(() => import('../pages/CompetitivePlayers.jsx'));
const CompetitiveCards = lazy(() => import('../pages/CompetitiveCards.jsx'));
const SharedDeck = lazy(() => import('../pages/decks/SharedDeck.jsx'));

export default [
  { path: '/marketplace/explore', component: RedirectTo, info: { to: '/marketplace/search' } },
  { path: '/marketplace/watchlist', component: Watchlist },
  { path: '/favorites', component: Watchlist },
  { path: '/product', component: RedirectTo, info: { to: '/product/box' } },
  { path: '/product/:kind', component: Products },
  { path: '/competitive', component: Competitive },
  { path: '/competitive/tournaments/:id?', component: CompetitiveTournaments },
  { path: '/competitive/decks/:deckId?', component: CompetitiveDecks },
  { path: '/competitive/decklists/:decklistId/sell', component: CompetitiveDecklistSell },
  { path: '/competitive/decklists/:decklistId', component: CompetitiveDecklist },
  { path: '/competitive/players/:playerId?', component: CompetitivePlayers },
  { path: '/competitive/cards/:cardId?', component: CompetitiveCards },
  { path: '/decks/:shareId', component: SharedDeck },
  // Where they were before; the edge forwards a full page load, this a link inside the app.
  { path: '/marketplace/competitive/*rest', component: RedirectTo, info: { to: (path) => stripGamePrefix(path).replace('/marketplace/competitive', '/competitive') } },
  { path: '/marketplace/sets', component: Sets },
  { path: '/marketplace/eras/:eraId?', component: Era },
  { path: '/marketplace/sets/:slug', component: Expansion },
  { path: '/marketplace/:lang/artists/:artistSlug?', component: Artist },
  { path: '/marketplace/:lang/users/:username', component: Seller },
  { path: '/marketplace/:lang/pokemon/:slug?', component: PokemonHub },
  { path: '/marketplace/:lang/rarities/:slug?', component: RarityHub },
  { path: '/marketplace/:lang/languages/:slug?', component: LanguageHub },
  { path: '/marketplace/:lang/guides/:slug?', component: Guides },
  { path: '/docs', component: RedirectTo, info: { to: '/about' } },
  { path: '/contact', component: Site },
  { path: '/privacy', component: Site },
  // Chrome Web Store privacy-policy URL for the Pokoin Sniper extension.
  { path: '/extension/privacy', component: Site },
  { path: '/earn', component: RedirectTo, info: { to: '/invite' } },
  { path: '/whitepaper', component: RedirectTo, info: { to: '/about' } },
  { path: '/health', component: RedirectTo, info: { to: '/about' } },
  { path: '/sitemap', component: SiteMap },
];
