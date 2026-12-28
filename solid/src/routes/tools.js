import { createComponent, lazy, Show } from 'solid-js';
import RedirectTo from '../pages/RedirectTo.jsx';
import { accountAdmin } from '../stores/account.js';

/**
 * Tools, admin and content pages: the test.pokoin.com review boards (gated off
 * public pokoin.com for non-admins), the Scan Connect desk and photo scan,
 * CardTrader sync review, admin, about and careers.
 */
const TestsDashboard = lazy(() => import('../pages/TestsDashboard.jsx'));
const Sanitize = lazy(() => import('../pages/Sanitize.jsx'));
const Espurr = lazy(() => import('../pages/Espurr.jsx'));
const Ocr = lazy(() => import('../pages/Ocr.jsx'));
const OcrArtists = lazy(() => import('../pages/OcrArtists.jsx'));
const ArtworkHover = lazy(() => import('../pages/ArtworkHover.jsx'));
const ArtCutSheet = lazy(() => import('../pages/ArtCutSheet.jsx'));
const JumbosBoard = lazy(() => import('../pages/JumbosBoard.jsx'));
const PokoVideoBoard = lazy(() => import('../pages/PokoVideoBoard.jsx'));
const PokoArchive = lazy(() => import('../pages/PokoArchive.jsx'));
const Admin = lazy(() => import('../pages/Admin.jsx'));
const Scan = lazy(() => import('../pages/Scan.jsx'));
const SyncReview = lazy(() => import('../pages/SyncReview.jsx'));
const ScanDesk = lazy(() => import('../pages/ScanDesk.jsx'));
const About = lazy(() => import('../pages/About.jsx'));
const Careers = lazy(() => import('../pages/Careers.jsx'));
const WorkingOnIt = lazy(() => import('../components/WorkingOnIt.jsx'));

function isInternalBoardAllowed() {
  if (import.meta.env.DEV) return true;
  const host = typeof window !== 'undefined' ? window.location.hostname : '';
  if (host === 'test.pokoin.com' || host === 'localhost' || host === '127.0.0.1') return true;
  return accountAdmin();
}

function gateBoard(Component, props = {}) {
  return () => createComponent(Show, {
    get when() { return isInternalBoardAllowed(); },
    get fallback() { return createComponent(RedirectTo, { to: '/marketplace' }); },
    get children() { return createComponent(Component, props); },
  });
}

export default [
  { path: '/tests', component: gateBoard(TestsDashboard) },
  { path: '/sanitize', component: gateBoard(Sanitize) },
  { path: '/espurr', component: gateBoard(Espurr) },
  { path: '/ocr', component: gateBoard(Ocr) },
  { path: '/ocr/artists', component: gateBoard(OcrArtists) },
  { path: '/artwork', component: gateBoard(ArtworkHover) },
  { path: '/artwork/cuts', component: gateBoard(ArtCutSheet) },
  { path: '/jumbos', component: gateBoard(JumbosBoard) },
  { path: '/poko', component: gateBoard(PokoVideoBoard) },
  { path: '/poko/archive', component: gateBoard(PokoArchive) },
  { path: '/admin', component: Admin },
  { path: '/marketplace/admin', component: Admin },
  { path: '/marketplace/admin/edit', component: Admin },
  { path: '/scan', component: Scan },
  { path: '/cardscan', component: Scan },
  { path: '/scancard', component: Scan },
  { path: '/dashboard/scan', component: ScanDesk },
  { path: '/inventory/scan', component: ScanDesk },
  { path: '/inventory/sync-review', component: SyncReview },
  { path: '/sync/review', component: SyncReview },
  { path: '/forum', component: RedirectTo, info: { to: '/marketplace' } },
  { path: '/forum/category/:categoryId', component: RedirectTo, info: { to: '/marketplace' } },
  { path: '/forum/topic/:topicId', component: RedirectTo, info: { to: '/marketplace' } },
  { path: '/about', component: About },
  { path: '/careers', component: Careers },
  { path: '/maintenance', component: gateBoard(WorkingOnIt, { preview: true, mode: 'maintenance' }) },
  { path: '/offline', component: gateBoard(WorkingOnIt, { preview: true, mode: 'offline' }) },
];
