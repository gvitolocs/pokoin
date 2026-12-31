import { createEffect, createSignal, For, Show } from 'solid-js';
import { useParams, useSearchParams } from '@solidjs/router';
import {
  cardImageSrc,
  fetchCompetitiveCard,
  fetchCompetitiveCards,
  fetchCompetitiveSets,
  placeSuffix,
  scanUrl,
} from '@market/competitive.js';
import CardArt from '../components/CardArt.jsx';
import CompetitiveNav, { CompCardTile, CompLoading, Flag, NotInSnapshot, Pager, Sprite, useAsync } from '../components/CompetitiveNav.jsx';
import { EmptyDesk } from '../components/Desk.jsx';
import { game, gameHref } from '@market/game.js';

function CardsList() {
  const [search, setSearch] = useSearchParams();
  const selectedSet = () => String(search.set || '');
  const page = () => Math.max(1, parseInt(search.page || '1', 10) || 1);
  const [queryInput, setQueryInput] = createSignal(String(search.q || ''));

  document.title = 'Competitive cards · Pokoin';

  const setsRes = useAsync(() => game().id, () => fetchCompetitiveSets());
  const cardsRes = useAsync(
    () => ({ game: game().id, set: selectedSet(), q: String(search.q || ''), page: page(), limit: 60 }),
    fetchCompetitiveCards,
  );

  return (
    <div class="page desk comp-page">
      <CompetitiveNav />
      <form
        class="shop-toolbar"
        onSubmit={(event) => {
          event.preventDefault();
          setSearch({ q: queryInput().trim() || undefined, page: undefined });
        }}
      >
        <p class="result-count"><strong>{Number(cardsRes.data()?.total || 0).toLocaleString('en-US')}</strong> cards</p>
        <input
          class="shop-search"
          value={queryInput()}
          onInput={(event) => setQueryInput(event.currentTarget.value)}
          placeholder="Search competitive cards or set codes"
          aria-label="Search competitive cards"
        />
        <select
          value={selectedSet()}
          onChange={(event) => setSearch({ set: event.currentTarget.value || undefined, page: undefined })}
          aria-label="Filter by set"
        >
          <option value="">All sets</option>
          <For each={setsRes.data()?.items || []}>
            {(st) => <option value={st.code}>{st.code} — {st.name}</option>}
          </For>
        </select>
      </form>
      <Show when={cardsRes.data()} fallback={<CompLoading />}>
        {(data) => (
          <>
            <Show
              when={(data().items || []).length}
              fallback={<EmptyDesk title="No cards match" lede="Try another set code or shorter name." />}
            >
              <div class="comp-card-grid">
                <For each={data().items}>
                  {(card) => (
                    <CompCardTile
                      href={gameHref(`/marketplace/competitive/cards/${card.id}`)}
                      src={cardImageSrc(card)}
                      name={card.name}
                      set={card.set}
                      num={card.num}
                      note={[`${card.set} ${card.num}`, card.type || card.supertype].filter(Boolean).join(' · ')}
                    />
                  )}
                </For>
              </div>
            </Show>
            <Pager
              page={data().page}
              totalPages={data().totalPages}
              onPage={(next) => setSearch({ page: next > 1 ? String(next) : undefined })}
            />
          </>
        )}
      </Show>
    </div>
  );
}

function CardDetail(props) {
  const res = useAsync(() => [game().id, props.cardId], ([, id]) => fetchCompetitiveCard(id));

  createEffect(() => res.data()?.card?.name, (name) => {
    document.title = `${name || 'Card'} · Pokoin`;
  });

  return (
    <Show when={!res.loading()} fallback={<div class="page desk comp-page"><CompetitiveNav /><CompLoading /></div>}>
      <Show when={res.data()} fallback={<NotInSnapshot>That card was not found.</NotInSnapshot>}>
        {(payload) => {
          const card = () => payload().card;
          const decks = () => payload().decks || [];
          const lists = () => payload().decklists || [];
          return (
            <div class="page desk comp-page">
              <CompetitiveNav />
              <nav class="crumbs">
                <a href={gameHref('/marketplace/competitive/cards')}>Cards</a>
                <span>/</span>
                <span>{card().name}</span>
              </nav>
              <div class="comp-card-hero">
                <CardArt src={cardImageSrc(card())} alt={card().name} />
                <div>
                  <h1>{card().name}</h1>
                  <p class="muted">
                    {card().set} {card().num}
                    {card().setName ? ` · ${card().setName}` : ''}
                    {card().type ? ` · ${card().type}` : ''}
                    {card().rarity ? ` · ${card().rarity}` : ''}
                  </p>
                  <p>
                    <Show
                      when={card().marketplacePath}
                      fallback={<a href={gameHref(`/marketplace/search?q=${encodeURIComponent(card().name)}`)}>Search Pokoin Marketplace</a>}
                    >
                      <a href={gameHref(card().marketplacePath)}>View live listings on Pokoin Marketplace</a>
                    </Show>
                  </p>
                  <h2>Used in archetypes</h2>
                  <Show when={decks().length} fallback={<p class="muted">No core archetype usage recorded yet.</p>}>
                    <div class="comp-table-wrap">
                      <table class="comp-table">
                        <thead>
                          <tr>
                            <th>Deck</th>
                            <th class="num">Avg</th>
                            <th class="num">Inclusion</th>
                            <th class="num">Meta share</th>
                          </tr>
                        </thead>
                        <tbody>
                          <For each={decks()}>
                            {(deck) => (
                              <tr>
                                <td>
                                  <a href={gameHref(`/marketplace/competitive/decks/${deck.id}`)}>
                                    <Sprite deck={deck} />
                                    {deck.name}
                                  </a>
                                </td>
                                <td class="num">{deck.avgCount ?? '—'}</td>
                                <td class="num">{deck.inclusionShare ? `${Number(deck.inclusionShare).toFixed(1)}%` : '—'}</td>
                                <td class="num">{Number(deck.share || 0).toFixed(2)}%</td>
                              </tr>
                            )}
                          </For>
                        </tbody>
                      </table>
                    </div>
                  </Show>
                  <Show when={lists().length}>
                    <h2>Recent decklists</h2>
                    <div class="comp-table-wrap">
                      <table class="comp-table">
                        <thead>
                          <tr>
                            <th>Copies</th>
                            <th>Deck</th>
                            <th>Player</th>
                            <th>Event</th>
                          </tr>
                        </thead>
                        <tbody>
                          <For each={lists()}>
                            {(row) => (
                              <tr>
                                <td>{row.count}×</td>
                                <td>
                                  <a href={gameHref(`/marketplace/competitive/decklists/${row.id}`)}>
                                    {row.deckName || `List ${row.id}`}
                                  </a>
                                </td>
                                <td>
                                  <Flag cc={row.flag} />
                                  {row.player || '—'}
                                </td>
                                <td>
                                  {row.eventName || row.event}
                                  {row.place ? ` · ${row.place}${placeSuffix(row.place)}` : ''}
                                </td>
                              </tr>
                            )}
                          </For>
                        </tbody>
                      </table>
                    </div>
                  </Show>
                </div>
              </div>
            </div>
          );
        }}
      </Show>
    </Show>
  );
}

/** /marketplace/competitive/cards[/:cardId]. */
export default function CompetitiveCards() {
  const params = useParams();
  return (
    <Show when={params.cardId} fallback={<CardsList />}>
      <CardDetail cardId={params.cardId} />
    </Show>
  );
}
