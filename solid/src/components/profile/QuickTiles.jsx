import { For, Show } from 'solid-js';
import { POKO_DISPLAY, POKO_PEER } from '@market/poko-chat.js';
import { DASHBOARD_HOME } from '@market/punchouts.js';
import { inviteLink } from '@market/referral.js';
import { openCookieSettings } from '../CookieBanner.jsx';
import { openThread } from '@market/chat-dock-store.js';
import { chatDock } from '../../lib/chat-dock-loader.js';
import { Icon } from './profile-icons.jsx';

/**
 * The account's places: a tile per place in its own colour, with the one or
 * two things people go there for as buttons.
 */
export default function QuickTiles(props) {
  function askPoko() {
    openThread(POKO_PEER, POKO_DISPLAY);
    chatDock.warm();
  }
  async function copyInvite() {
    try {
      await navigator.clipboard.writeText(inviteLink(props.username));
      props.onNote('Invite link copied');
    } catch (_) {
      props.onNote('Could not copy the link. Open Invite to copy it there.');
    }
  }
  const tiles = () => [
    { id: 'store', title: 'MyPokoin', to: '/mypokoin', actions: [['Scan', '/dashboard/scan'], ['Pricer', '/mypokoin/pricer']] },
    { id: 'orders', title: 'Orders', to: '/orders', badge: props.toShip ? `${props.toShip} to ship` : '', actions: [['Sold', '/orders?tab=sales'], ['Bought', '/orders?tab=purchases']] },
    { id: 'collection', title: 'Collection', to: '/mypokoin/collection', actions: [['Trade Safe', '/mypokoin/safe'], ['Portfolio', '/marketplace/portfolio']] },
    { id: 'wallet', title: 'Wallet', to: '/wallet', actions: [['Buy PKN', '/buy']] },
    { id: 'dashboard', title: 'Dashboard', to: DASHBOARD_HOME, actions: [['Fulfilment', '/mypokoin/fulfilment'], ['Tax', '/mypokoin/tax']] },
    { id: 'sheet', title: 'Spreadsheet', to: '/mypokoin/spreadsheet', actions: [['Bulk edit', '/mypokoin/bulk-edit'], ['Export', '/mypokoin/import']] },
    { id: 'messages', title: 'Messages', to: '/messages', actions: [['Ask Poko', askPoko]] },
    { id: 'watchlist', title: 'Watchlist', to: '/marketplace/watchlist', actions: [['Find cards', '/marketplace/search']] },
    { id: 'invite', title: 'Invite', to: '/invite', actions: props.username ? [['Copy link', copyInvite]] : [] },
    { id: 'mail', title: 'Emails', to: '/email-preferences', actions: [['Privacy', '/privacy'], ['Cookies', openCookieSettings]] },
    ...(props.admin ? [{ id: 'admin', title: 'Admin', to: '/admin', actions: [['Logos', '/marketplace/admin/edit']] }] : []),
  ];
  return (
    <nav class="quick-grid" aria-label="Your places">
      <For each={tiles()} keyed={(tile) => tile.id}>
        {(tile) => (
          <div class="quick-tile" data-tone={tile().id}>
            <a class="quick-main" href={tile().to}>
              <span class="quick-icon"><Icon name={tile().id} size={30} /></span>
              <strong>{tile().title}</strong>
              <Show when={tile().badge}><span class="quick-badge">{tile().badge}</span></Show>
            </a>
            <Show when={tile().actions.length}>
              <div class="quick-actions">
                <For each={tile().actions}>
                  {([label, run]) => (typeof run === 'string'
                    ? <a href={run}>{label}</a>
                    : <button type="button" onClick={run}>{label}</button>)}
                </For>
              </div>
            </Show>
          </div>
        )}
      </For>
    </nav>
  );
}
