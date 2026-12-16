import { createEffect, createSignal, For, Show } from 'solid-js';
import { useParams, useSearchParams } from '@solidjs/router';
import {
  cardDestinationHref,
  cardImageSrc,
  fetchCompetitiveDeck,
  fetchCompetitiveDecks,
  placeSuffix,
  scanUrl,
  shareTierClass,
} from '@market/competitive.js';
import CardArt from '../components/CardArt.jsx';
import CompetitiveNav, { CompLoading, Flag, NotInSnapshot, Pager, PlaceBadge, Sprite, useAsync } from '../components/CompetitiveNav.jsx';
import { DeskPanel } from '../components/Desk.jsx';
import { game, gameHref, isPokemonGame } from '@market/game.js';

function DecksList() {
  const [search, setSearch] = useSearchParams();
  const format = () => String(search.format || 'standard');
  const rank = () => String(search.rank || 'points');
  const page = () => Math.max(1, parseInt(search.page || '1', 10) || 1);
  const [queryInput, setQueryInput] = createSignal(String(search.q || ''));

  document.title = 'Decks · Pokoin';

  const res = useAsync(
    () => ({ game: game().id, format: format(), rank: rank(), q: String(search.q || ''), page: page(), limit: 100 }),
    fetchCompetitiveDecks,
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
        <p class="result-count"><strong>{Number(res.data()?.total || 0).toLocaleString('en-US')}</strong> archetypes</p>
        <input
          class="shop-search"
          value={queryInput()}
          onInput={(event) => setQueryInput(event.currentTarget.value)}
          placeholder="Search decks"
          aria-label="Search decks"
        />
        <select
          value={format()}
          onChange={(event) => setSearch({ format: event.currentTarget.value === 'standard' ? undefined : event.currentTarget.value, page: undefined })}
          aria-label="Format"
        >
          <option value="standard">Standard</option>
          <option value="expanded">Expanded</option>
          <option value="all">All formats</option>
        </select>
        <select
          value={rank()}
          onChange={(event) => setSearch({ rank: event.currentTarget.value === 'points' ? undefined : event.currentTarget.value, page: undefined })}
          aria-label="Sort decks"
        >
          <option value="points">Rank by points</option>
          <option value="share">Rank by share</option>
          <option value="wins">Rank by wins</option>
          <option value="name">Sort by name</option>
        </select>
      </form>
      <Show when={res.data()} fallback={<CompLoading />}>
        {(data) => (
          <>
            <DeskPanel flush>
              <div class="comp-table-wrap">
                <table class="comp-table">
                  <thead>
                    <tr>
                      <th>#</th>
                      <th>Deck</th>
                      <th class="num">Points</th>
                      <th>Share</th>
                    </tr>
                  </thead>
                  <tbody>
                    <For each={data().items || []}>
                      {(deck, index) => (
                        <tr>
                          <td><PlaceBadge place={((data().page - 1) * data().limit) + index() + 1} compact /></td>
                          <td>
                            <a href={gameHref(`/marketplace/competitive/decks/${deck.id}`)}>
                              <Sprite deck={deck} />
                              {deck.name}
                            </a>
                          </td>
                          <td class="num">{Number(deck.points || 0).toLocaleString('en-US')}</td>
                          <td>
                            <span class={`comp-share ${shareTierClass(deck.share)}`}>
                              <span class="comp-share-num">{Number(deck.share || 0).toFixed(2)}%</span>
                              <span class="share-bar"><i style={{ width: `${Math.min(100, Number(deck.share || 0) * 2.5)}%` }} /></span>
                            </span>
                          </td>
                        </tr>
                      )}
                    </For>
                  </tbody>
                </table>
              </div>
            </DeskPanel>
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

function DeckDetail(props) {
  const res = useAsync(() => [game().id, props.deckId], ([, id]) => fetchCompetitiveDeck(id));

  createEffect(() => res.data()?.deck?.name, (name) => {
    document.title = `${name || 'Deck'} · Pokoin`;
  });

  return (
    <Show when={!res.loading()} fallback={<div class="page desk comp-page"><CompetitiveNav /><CompLoading /></div>}>
      <Show when={res.data()} fallback={<NotInSnapshot>That deck was not found.</NotInSnapshot>}>
        {(payload) => {
          const deck = () => payload().deck;
          const coreCards = () => payload().coreCards || [];
          const results = () => payload().results || [];
          const players = () => payload().players || [];
          const lists = () => payload().decklists || [];
          const heroSrc = () => deck().heroScanUrl || (isPokemonGame() ? scanUrl(deck().set, deck().num) : '');
          return (
            <div class="page desk comp-page">
              <CompetitiveNav />
              <nav class="crumbs">
                <a href={gameHref('/marketplace/competitive/decks')}>Decks</a>
                <span>/</span>
                <span>{deck().name}</span>
              </nav>
              <header class="comp-card-hero">
                <Show when={heroSrc()}>
                  <CardArt src={heroSrc()} alt={deck().name} />
                </Show>
                <div>
                  <h1>
                    <Sprite deck={deck()} />
                    {deck().name}
                  </h1>
                  <p class="muted">
                    {Number(deck().points || 0).toLocaleString('en-US')} pts · {Number(deck().share || 0).toFixed(2)}% share
                    <Show when={deck().earningsText}> · {deck().earningsText} lifetime</Show>
                    <Show when={deck().regionalTop8}> · {deck().regionalTop8} Regional Top 8s ({deck().regionalWins || 0} wins)</Show>
                    <Show when={deck().internationalTop8}> · {deck().internationalTop8} IC Top 8s ({deck().internationalWins || 0} wins)</Show>
                  </p>
                </div>
              </header>

              <Show when={coreCards().length}>
                <section>
                  <h2>Core cards</h2>
                  <div class="comp-card-grid">
                    <For each={coreCards()}>
                      {(card) => (
                        <a class="comp-card-tile" href={gameHref(cardDestinationHref(card))}>
                          <CardArt src={cardImageSrc(card)} alt={card.name} />
                          <strong>{card.name}</strong>
                          <span class="muted">
                            {card.count ? `${card.count}×` : ''}
                            {card.inclusionShare ? ` in ${Number(card.inclusionShare).toFixed(1)}%` : ''}
                          </span>
                        </a>
                      )}
                    </For>
                  </div>
                </section>
              </Show>

              <section>
                <h2>Recent results</h2>
                <Show when={results().length} fallback={<p class="muted">Results are syncing for this archetype.</p>}>
                  <div class="comp-table-wrap">
                    <table class="comp-table">
                      <thead>
                        <tr>
                          <th>#</th>
                          <th>Player</th>
                          <th>Tournament</th>
                          <th>List</th>
                        </tr>
                      </thead>
                      <tbody>
                        <For each={results()}>
                          {(row) => (
                            <tr>
                              <td><PlaceBadge place={row.place} label={row.placeLabel || `${row.place}${placeSuffix(row.place)}`} /></td>
                              <td>
                                <Show when={row.playerId} fallback={<strong class="comp-player-bold">{row.player}</strong>}>
                                  <a class="comp-player-bold" href={gameHref(`/marketplace/competitive/players/${row.playerId}`)}>{row.player}</a>
                                </Show>
                              </td>
                              <td>
                                <a href={gameHref(`/marketplace/competitive/tournaments/${row.tid || row.tournamentId}`)}>
                                  {row.tournamentName || row.tid || row.tournamentId}
                                </a>
                              </td>
                              <td>
                                <Show when={row.list && row.hasList} fallback="—">
                                  <a href={gameHref(`/marketplace/competitive/decklists/${row.list}`)}>View list</a>
                                </Show>
                              </td>
                            </tr>
                          )}
                        </For>
                      </tbody>
                    </table>
                  </div>
                </Show>
              </section>

              <Show when={players().length}>
                <section>
                  <h2>Top players</h2>
                  <div class="comp-table-wrap">
                    <table class="comp-table">
                      <thead>
                        <tr>
                          <th>#</th>
                          <th>Player</th>
                          <th class="num">Points</th>
                        </tr>
                      </thead>
                      <tbody>
                        <For each={players()}>
                          {(pl, idx) => (
                            <tr>
                              <td>{pl.rank || idx() + 1}</td>
                              <td>
                                <a href={gameHref(`/marketplace/competitive/players/${pl.id}`)}>
                                  <Flag cc={pl.flag} />
                                  {pl.name}
                                </a>
                              </td>
                              <td class="num">{Number(pl.points || 0).toLocaleString('en-US')}</td>
                            </tr>
                          )}
                        </For>
                      </tbody>
                    </table>
                  </div>
                </section>
              </Show>

              <Show when={lists().length}>
                <section>
                  <h2>Decklists</h2>
                  <div class="comp-table-wrap">
                    <table class="comp-table">
                      <thead>
                        <tr>
                          <th>Player</th>
                          <th>Event</th>
                        </tr>
                      </thead>
                      <tbody>
                        <For each={lists()}>
                          {(row) => (
                            <tr>
                              <td>
                                <a href={gameHref(`/marketplace/competitive/decklists/${row.id}`)}>
                                  <Flag cc={row.flag} />
                                  {row.player || `List ${row.id}`}
                                </a>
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
                </section>
              </Show>
            </div>
          );
        }}
      </Show>
    </Show>
  );
}

/** /marketplace/competitive/decks[/:deckId]. */
export default function CompetitiveDecks() {
  const params = useParams();
  return (
    <Show when={params.deckId} fallback={<DecksList />}>
      <DeckDetail deckId={params.deckId} />
    </Show>
  );
}
