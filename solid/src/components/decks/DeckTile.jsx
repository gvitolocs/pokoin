import { createSignal, For, Show } from 'solid-js';
import { GAMES } from '@market/game.js';
import { gameThemeStyle } from '@market/game-themes.js';
import { dismissWhileOpen } from '../../lib/dismiss.js';
import { GameIcon } from '../SearchToggles.jsx';
import DeckMoney from './DeckMoney.jsx';
import {
  AlertCircleIcon,
  CheckCircleIcon,
  CopyIcon,
  InfoCircleIcon,
  MoreIcon,
  OpenIcon,
  ShareIcon,
  TrashIcon,
} from './DeckIcons.jsx';

/** Single deck tile with 3-card fan, game icon, rule state icon, owned share, price, and action menu. */
export default function DeckTile(props) {
  const [menuOpen, setMenuOpen] = createSignal(false);
  let menuRef;
  dismissWhileOpen(menuOpen, () => menuRef, () => setMenuOpen(false));

  const gameMeta = () => GAMES[props.deck.game] || { id: props.deck.game, name: props.deck.game };
  const fan = () => props.fan || [];
  const ruleState = () => props.ruleState || 'ok';
  const ruleTitle = () => (ruleState() === 'error'
    ? 'Rule issues'
    : (ruleState() === 'note' ? 'Notes' : 'Legal'));

  function act(fn) {
    setMenuOpen(false);
    fn?.(props.deck);
  }

  return (
    <article class="dk-tile" style={gameThemeStyle(gameMeta())}>
      <a class="dk-tile-link" href={props.href} aria-label={`Open ${props.deck.name || 'deck'}`}>
        <div class="dk-tile-fan" aria-hidden="true">
          <Show
            when={fan().length}
            fallback={<span class="dk-tile-fan-empty"><GameIcon game={gameMeta()} /></span>}
          >
            <For each={fan().slice(0, 3)}>
              {(src, idx) => (
                <div class={`dk-tile-fan-card is-pos-${idx()}`}>
                  <img src={src} alt="" loading="lazy" decoding="async" />
                </div>
              )}
            </For>
          </Show>
        </div>

        <div class="dk-tile-meta">
          <div class="dk-tile-top">
            <span class="dk-tile-game" title={gameMeta().name}>
              <GameIcon game={gameMeta()} />
            </span>
            <strong class="dk-tile-name">{props.deck.name || 'Untitled deck'}</strong>
            <span
              class={['dk-rule-dot', `is-${ruleState()}`]}
              title={ruleTitle()}
              aria-label={ruleTitle()}
            >
              <Show
                when={ruleState() === 'ok'}
                fallback={ruleState() === 'error' ? <AlertCircleIcon size={15} /> : <InfoCircleIcon size={15} />}
              >
                <CheckCircleIcon size={15} />
              </Show>
            </span>
          </div>

          <div class="dk-tile-stats">
            <span class="dk-tile-count">{props.countLabel}</span>
            <Show when={props.ownedLabel}>
              <span class="dk-tile-owned">{props.ownedLabel}</span>
            </Show>
            <Show when={props.pricePkn > 0}>
              <DeckMoney pkn={props.pricePkn} compact class="dk-tile-price" />
            </Show>
          </div>
        </div>
      </a>

      <div class="dk-tile-menu-wrap" ref={(node) => { menuRef = node; }}>
        <button
          type="button"
          class="dk-tile-menu-btn"
          aria-label={`Actions for ${props.deck.name || 'deck'}`}
          aria-haspopup="menu"
          aria-expanded={String(menuOpen())}
          onClick={(e) => {
            e.preventDefault();
            e.stopPropagation();
            setMenuOpen((v) => !v);
          }}
        >
          <MoreIcon size={18} />
        </button>

        <Show when={menuOpen()}>
          <ul class="dk-menu" role="menu" aria-label="Deck actions">
            <li role="none">
              <button type="button" role="menuitem" onClick={() => act(props.onOpen)}>
                <OpenIcon size={15} />
                <span>Open</span>
              </button>
            </li>
            <li role="none">
              <button type="button" role="menuitem" onClick={() => act(props.onCopy)}>
                <CopyIcon size={15} />
                <span>Copy</span>
              </button>
            </li>
            <li role="none">
              <button type="button" role="menuitem" onClick={() => act(props.onShare)}>
                <ShareIcon size={15} />
                <span>Share</span>
              </button>
            </li>
            <li role="none">
              <button type="button" role="menuitem" class="is-danger" onClick={() => act(props.onDelete)}>
                <TrashIcon size={15} />
                <span>Delete</span>
              </button>
            </li>
          </ul>
        </Show>
      </div>
    </article>
  );
}
