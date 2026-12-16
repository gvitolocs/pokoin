import { createEffect, For, Show } from 'solid-js';
import { useParams } from '@solidjs/router';
import {
  cardDestinationHref,
  fetchCompetitiveDecklist,
  placeSuffix,
} from '@market/competitive.js';
import CompetitiveNav, { CompLoading, Flag, NotInSnapshot, PlaceBadge, useAsync } from '../components/CompetitiveNav.jsx';
import { game, gameHref } from '@market/game.js';

function Column(props) {
  const count = () => (props.rows || []).reduce((sum, row) => sum + Number(row.count || 0), 0);
  return (
    <Show when={(props.rows || []).length > 0}>
      <div class="deck-col">
        <h3>{props.title} ({count()})</h3>
        <For each={props.rows || []}>
          {(row) => (
            <div>
              <span class="qty">{row.count}</span>
              {' '}
              <a href={gameHref(cardDestinationHref(row))}>
                {row.name}
                <Show when={row.set && row.num}>
                  {' '}
                  <span class="muted">{row.set} {row.num}</span>
                </Show>
              </a>
            </div>
          )}
        </For>
      </div>
    </Show>
  );
}

/** /marketplace/competitive/decklists/:decklistId. */
export default function CompetitiveDecklist() {
  const params = useParams();
  const res = useAsync(() => [game().id, params.decklistId], ([, id]) => fetchCompetitiveDecklist(id));

  createEffect(() => res.data()?.decklist?.deckName, (name) => {
    document.title = `${name || 'Decklist'} · Pokoin`;
  });

  return (
    <Show when={!res.loading()} fallback={<div class="page desk comp-page"><CompetitiveNav /><CompLoading /></div>}>
      <Show when={res.data()} fallback={<NotInSnapshot>That decklist was not found.</NotInSnapshot>}>
        {(payload) => {
          const list = () => payload().decklist;
          const sections = () => payload().sections || [];
          return (
            <div class="page desk comp-page">
              <CompetitiveNav />
              <nav class="crumbs">
                <a href={gameHref('/marketplace/competitive/decks')}>Decks</a>
                <Show when={list().deck}>
                  <span>/</span>
                  <a href={gameHref(`/marketplace/competitive/decks/${list().deck}`)}>{list().deckName || 'Deck'}</a>
                </Show>
                <span>/</span>
                <span>List {list().id}</span>
              </nav>
              <header class="comp-infobox">
                <h1>{list().deckName || 'Decklist'}</h1>
                <p class="muted">
                  <Show when={list().place}>
                    <PlaceBadge place={list().place} label={`${list().place}${placeSuffix(list().place)} Place`} />
                    {' '}
                  </Show>
                  <Flag cc={list().flag} />
                  <Show
                    when={list().playerId && !String(list().playerId).startsWith('jp-')}
                    fallback={<strong class="comp-player-bold">{list().player || 'Player'}</strong>}
                  >
                    <a class="comp-player-bold" href={gameHref(`/marketplace/competitive/players/${list().playerId}`)}>{list().player}</a>
                  </Show>
                  <Show when={list().event}>
                    {' · '}
                    <a href={gameHref(`/marketplace/competitive/tournaments/${list().event}`)}>
                      {list().eventName || list().event}
                    </a>
                  </Show>
                  <Show when={list().date}>
                    {' · '}
                    {list().date}
                  </Show>
                </p>
              </header>
              <div class="decklist-main">
                <Show
                  when={sections().length > 0}
                  fallback={(
                    <>
                      <Column title="Pokémon" rows={payload().pokemon} />
                      <Column title="Trainer" rows={payload().trainer} />
                      <Column title="Energy" rows={payload().energy} />
                    </>
                  )}
                >
                  <For each={sections()}>
                    {(sec) => <Column title={sec.label} rows={sec.cards} />}
                  </For>
                </Show>
              </div>
            </div>
          );
        }}
      </Show>
    </Show>
  );
}
