import { POKO_SILVER_NOTE, pokoAsk } from '@market/poko-chat.js';
import { accountProfileKnown, accountSilver } from '../stores/account.js';
import { authUid, signedIn } from '../stores/auth.js';
import { pokoAskRefusedUid } from '../lib/poko-thread.js';
import UnlockSilverLink from './UnlockSilverLink.jsx';

/**
 * Whether this visitor reads the assistant but may not ask it: the account rule
 * and the 403 the thread saw, in one answer. Every blocked behaviour in the dock
 * and on `/messages` reads this, so none of them can drift apart.
 */
export function pokoLocked() {
  return pokoAsk({
    signedIn: signedIn(),
    profileKnown: accountProfileKnown(),
    silver: accountSilver(),
    refusedUid: pokoAskRefusedUid(),
    uid: authUid(),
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
      <p class="poko-silver-lock-line">
        <span class="pkm-silver-pill is-xs">Pokoin Silver</span>
        <span>{POKO_SILVER_NOTE}</span>
      </p>
      <p class="poko-silver-lock-note">Your sync decisions and price-drop alerts stay here.</p>
      <UnlockSilverLink />
    </div>
  );
}
