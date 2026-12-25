import { SILVER_PRICE_PKN } from '@market/silver.js';
import AppLink from './AppLink.jsx';

/** The one way a page offers Silver: the same price line the pricing gate shows. */
export default function UnlockSilverLink() {
  return <AppLink class="btn" to="/profile">Unlock Silver · {SILVER_PRICE_PKN} PKN</AppLink>;
}
