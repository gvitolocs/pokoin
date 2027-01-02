import { loadMypokoinPreview } from '../pages/mypokoin-preview.js';
import { loadToolPreview } from '../pages/tool-preview.js';
import { lazy } from 'solid-js';
import RedirectTo from '../pages/RedirectTo.jsx';

/**
 * Account, seller and onboarding pages (the React app's URLs).
 * Every page is its own chunk. React registered each path with and without a
 * trailing slash; the Solid router matches both.
 */
const Join = lazy(() => import('../pages/Join.jsx'));
const Invite = lazy(() => import('../pages/Invite.jsx'));
const EmailPreferences = lazy(() => import('../pages/EmailPreferences.jsx'));
const ExtensionAuthBridge = lazy(() => import('../pages/ExtensionAuthBridge.jsx'));
const ExtensionDownload = lazy(() => import('../pages/ExtensionDownload.jsx'));
const ConnectCardRails = lazy(() => import('../pages/ConnectCardRails.jsx'));
const Auth = lazy(() => import('../pages/Auth.jsx'));
const AppSignIn = lazy(() => import('../pages/AppSignIn.jsx'));
const AppConnect = lazy(async () => { await loadToolPreview(); return import('../pages/AppConnect.jsx'); });
const AppBasket = lazy(async () => { await loadToolPreview(); return import('../pages/AppBasket.jsx'); });
const CardTraderZero = lazy(async () => { await loadMypokoinPreview(); return import('../pages/CardTraderZero.jsx'); });
const CardTraderOneDay = lazy(() => import('../pages/CardTraderOneDay.jsx'));
const ZeroPicked = lazy(async () => { await loadMypokoinPreview(); return import('../pages/ZeroPicked.jsx'); });
const Messages = lazy(() => import('../pages/Messages.jsx'));
const Conversation = lazy(() => import('../pages/Messages.jsx').then((m) => ({ default: m.Conversation })));
const Inventory = lazy(async () => { await loadMypokoinPreview(); return import('../pages/Inventory.jsx'); });
const SellSpreadsheet = lazy(() => import('../pages/SellSpreadsheet.jsx'));
const Associate = lazy(() => import('../pages/Associate.jsx'));
const Portfolio = lazy(() => import('../pages/Portfolio.jsx'));
const Profile = lazy(async () => { await loadMypokoinPreview(); return import('../pages/Profile.jsx'); });
const SellerHome = lazy(() => import('../pages/SellerHome.jsx'));
const ExpansionBulk = lazy(async () => { await loadMypokoinPreview(); return import('../pages/ExpansionBulk.jsx'); });
const BulkEditStock = lazy(async () => { await loadMypokoinPreview(); return import('../pages/BulkEditStock.jsx'); });
const RarityFloors = lazy(async () => { await loadMypokoinPreview(); return import('../pages/RarityFloors.jsx'); });
const FulfilmentPipeline = lazy(async () => { await loadMypokoinPreview(); return import('../pages/FulfilmentPipeline.jsx'); });
const CancelledRelist = lazy(async () => { await loadMypokoinPreview(); return import('../pages/CancelledRelist.jsx'); });
const SyncJobs = lazy(async () => { await loadMypokoinPreview(); return import('../pages/SyncJobs.jsx'); });
const PurchasesTax = lazy(async () => { await loadMypokoinPreview(); return import('../pages/PurchasesTax.jsx'); });
const NewDeck = lazy(() => import('../pages/decks/NewDeck.jsx'));
const DeckBuilder = lazy(() => import('../pages/decks/DeckBuilder.jsx'));

export default [
  { path: '/stock', component: RedirectTo, info: { to: '/mypokoin' } },
  { path: '/join/:code', component: Join },
  { path: '/invite', component: Invite },
  { path: '/ambassadorprogram', component: RedirectTo, info: { to: '/invite' } },
  { path: '/email-preferences', component: EmailPreferences },
  { path: '/extension/auth-bridge', component: ExtensionAuthBridge },
  // Silver-only Chrome extension download; the zip itself is GET /api/extension-download.
  { path: '/extension', component: ExtensionDownload },
  { path: '/extension.zip', component: ExtensionDownload },
  { path: '/connect/cardrails', component: ConnectCardRails },
  { path: '/auth', component: Auth },
  // Where the QR of the sign-in page leads: the phone's yes or no.
  { path: '/app/signin', component: AppSignIn },
  // Where the link of a terminal tool leads: yes or no to that program, and the basket it prepared.
  { path: '/app/connect', component: AppConnect },
  { path: '/app/basket', component: AppBasket },
  { path: '/mypokoin/zero', component: CardTraderZero },
  { path: '/mypokoin/picked', component: ZeroPicked },
  { path: '/mypokoin/1dr', component: CardTraderOneDay },
  { path: '/messages', component: Messages },
  { path: '/messages/:username', component: Conversation },
  { path: '/mypokoin/spreadsheet', component: SellSpreadsheet },
  { path: '/mypokoin/expansion-bulk', component: ExpansionBulk },
  { path: '/mypokoin/bulk-edit', component: BulkEditStock },
  { path: '/mypokoin/rarity-floors', component: RarityFloors },
  { path: '/mypokoin/fulfilment', component: FulfilmentPipeline },
  { path: '/mypokoin/relist', component: CancelledRelist },
  { path: '/mypokoin/jobs', component: SyncJobs },
  { path: '/mypokoin/tax', component: PurchasesTax },
  { path: '/mypokoin/import', component: Inventory },
  { path: '/mypokoin/settings', component: Inventory },
  { path: '/mypokoin/pricer', component: Inventory },
  { path: '/mypokoin/collection/decks', component: Inventory },
  { path: '/mypokoin/collection', component: Inventory },
  { path: '/mypokoin/decks/new', component: NewDeck },
  { path: '/mypokoin/decks/:deckId', component: DeckBuilder },
  { path: '/mypokoin/safe', component: Inventory },
  { path: '/mypokoin/location/:location', component: Inventory },
  { path: '/mypokoin', component: Inventory },
  { path: '/associate', component: Associate },
  { path: '/marketplace/portfolio/:listingId?', component: Portfolio },
  { path: '/profile', component: Profile },
  { path: '/dashboard', component: SellerHome },
  { path: '/inventory', component: RedirectTo, info: { to: '/mypokoin' } },
  // Marketing/markdown shorthand: the seller desk is the place where you list cards.
  { path: '/sell', component: RedirectTo, info: { to: '/mypokoin' } },
  { path: '/collection', component: RedirectTo, info: { to: '/mypokoin/collection' } },
  { path: '/safe', component: RedirectTo, info: { to: '/mypokoin/safe' } },
  { path: '/ambassador', component: RedirectTo, info: { to: '/invite' } },
  // Dev-only fixture layout of the dashboard, as in React.
  ...(import.meta.env.DEV ? [{ path: '/dash-preview', component: SellerHome }] : []),
];
