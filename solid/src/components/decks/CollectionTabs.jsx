import { For, Show } from 'solid-js';
import { useGameNavigate } from '../../lib/game-navigate.js';
import { CardsIcon, DecksIcon } from './DeckIcons.jsx';

/** Cards / My decks tab bar on /mypokoin/collection and /mypokoin/collection/decks. */
export default function CollectionTabs(props) {
  const navigate = useGameNavigate();
  const active = () => (props.active === 'decks' ? 'decks' : 'cards');
  const suffix = () => (props.search || '');
  const tabs = () => [
    { id: 'cards', label: 'Cards', href: `/mypokoin/collection${suffix()}`, count: props.cardsCount, icon: CardsIcon },
    { id: 'decks', label: 'My decks', href: `/mypokoin/collection/decks${suffix()}`, count: props.decksCount, icon: DecksIcon },
  ];

  function onKeyDown(event, idx) {
    const list = tabs();
    let nextIdx = -1;
    if (event.key === 'ArrowRight') nextIdx = (idx + 1) % list.length;
    else if (event.key === 'ArrowLeft') nextIdx = (idx - 1 + list.length) % list.length;
    else if (event.key === 'Home') nextIdx = 0;
    else if (event.key === 'End') nextIdx = list.length - 1;
    if (nextIdx < 0) return;
    event.preventDefault();
    const target = list[nextIdx];
    document.getElementById(`collection-tab-${target.id}`)?.focus();
    navigate(target.href);
  }

  return (
    <div class="dk-col-tabs" role="tablist" aria-label="Collection view">
      <For each={tabs()}>
        {(tab, idx) => {
          const IconCmp = tab.icon;
          const selected = () => active() === tab.id;
          return (
            <a
              id={`collection-tab-${tab.id}`}
              role="tab"
              href={tab.href}
              aria-selected={String(selected())}
              aria-controls={`collection-panel-${tab.id}`}
              tabIndex={selected() ? 0 : -1}
              class={['dk-col-tab', { on: selected() }]}
              onKeyDown={(e) => onKeyDown(e, idx())}
            >
              <IconCmp size={16} />
              <span>{tab.label}</span>
              <Show when={Number.isFinite(tab.count)}>
                <em class="dk-col-count">{tab.count}</em>
              </Show>
            </a>
          );
        }}
      </For>
    </div>
  );
}
