import { loadMypokoinPreview } from '../pages/mypokoin-preview.js';
import { lazy } from 'solid-js';
import RedirectTo from '../pages/RedirectTo.jsx';

/**
 * Buying and money pages. Every page is its own chunk; /orders unifies
 * purchases, live escrow orders, and sold history (including CardTrader sales).
 */
const Cart = lazy(() => import('../pages/Cart.jsx'));
const Checkout = lazy(() => import('../pages/Checkout.jsx'));
const Orders = lazy(async () => { await loadMypokoinPreview(); return import('../pages/Orders.jsx'); });
const Buy = lazy(() => import('../pages/Buy.jsx'));
const BuySell = lazy(async () => { await loadMypokoinPreview(); return import('../pages/BuySell.jsx'); });
const Wallet = lazy(() => import('../pages/Wallet.jsx'));
const Flex = lazy(() => import('../pages/Flex.jsx'));
const Shipping = lazy(() => import('../pages/Shipping.jsx'));
const Protection = lazy(() => import('../pages/Protection.jsx'));

export default [
  { path: '/cart', component: Cart },
  { path: '/checkout', component: Checkout },
  { path: '/orders', component: Orders },
  { path: '/bought', component: RedirectTo, info: { to: '/orders?tab=purchases' } },
  { path: '/sales', component: Orders },
  { path: '/buy', component: Buy },
  // CardGTS (formerly BuySell). /buysell stays so links already sent in emails keep working.
  { path: '/cardgts', component: BuySell },
  { path: '/buysell', component: BuySell },
  { path: '/wallet', component: Wallet },
  { path: '/exchange', component: RedirectTo, info: { to: '/wallet' } },
  { path: '/swap', component: RedirectTo, info: { to: '/wallet' } },
  // Back-compat alias: NFT holdings live on the MyPokoin Collection tab.
  { path: '/nft', component: RedirectTo, info: { to: '/mypokoin/collection' } },
  { path: '/flex', component: Flex },
  { path: '/shipping', component: Shipping },
  { path: '/protection', component: Protection },
  { path: '/marketplace/signal', component: RedirectTo, info: { to: '/marketplace' } },
];
