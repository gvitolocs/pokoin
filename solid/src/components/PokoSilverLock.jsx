import { POKO_FULL_NAME, pokoAccess } from '@market/poko-chat.js';
import { SILVER_PRICE_PKN } from '@market/silver.js';
import { accountProfile, accountSilver } from '../stores/account.js';
import { signedIn } from '../stores/auth.js';
import AppLink from './AppLink.jsx';

/** Whether this visitor reads the assistant but may not ask it. */
export function pokoLocked() {
  return pokoAccess({
    signedIn: signedIn(),
    profileKnown: Boolean(accountProfile()),
    silver: accountSilver(),
  }) === 'locked';
}

/**
 * Stands in for the assistant composer for a signed-in member without Silver.
 * Reading the thread stays open, so this only says who may be asked and where
 * to unlock it.
 */
export default function PokoSilverLock(props) {
  return (
    <div class={['poko-silver-lock', { 'is-compact': props.compact }]} data-testid="poko-silver-lock">
      <span class="pkm-silver-pill">Pokoin Silver</span>
      <p class="poko-silver-lock-line">{POKO_FULL_NAME} is part of Pokoin Silver.</p>
      <p class="poko-silver-lock-note">Your sync decisions and price-drop alerts stay here.</p>
      <AppLink class="btn" to="/profile">Unlock Silver · {SILVER_PRICE_PKN} PKN</AppLink>
    </div>
  );
}
