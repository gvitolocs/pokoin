import { createEffect, createSignal, For, Show } from 'solid-js';
import { useParams, useSearchParams } from '@solidjs/router';
import {
  ALL_REGIONS,
  REGION_LABEL,
  fetchCompetitivePlayer,
  fetchCompetitivePlayers,
  money,
  placeSuffix,
} from '@market/competitive.js';
import CompetitiveNav, { CompLoading, Flag, NotInSnapshot, Pager, PlaceBadge, Sprite, useAsync } from '../components/CompetitiveNav.jsx';
import { DeskPanel } from '../components/Desk.jsx';
import { game, gameHref } from '@market/game.js';

const RANKS = [
  ['points', 'Points'],
  ['earnings', 'Earnings'],
  ['day2', 'Day 2 finishes'],
  ['top8', 'Top 8 finishes'],
  ['wins', 'Tournament wins'],
];

function PlayersList() {
  const [search, setSearch] = useSearchParams();
  const rank = () => String(search.rank || 'points');
  const region = () => String(search.region || '');
  const page = () => Math.max(1, parseInt(search.page || '1', 10) || 1);
  const [queryInput, setQueryInput] = createSignal(String(search.q || ''));

  document.title = 'Rankings · Pokoin';

  const res = useAsync(
    () => ({ game: game().id, rank: rank(), region: region(), q: String(search.q || ''), page: page(), limit: 50 }),
    fetchCompetitivePlayers,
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
        <p class="result-count"><strong>{Number(res.data()?.total || 0).toLocaleString('en-US')}</strong> players</p>
        <input
          class="shop-search"
          value={queryInput()}
          onInput={(event) => setQueryInput(event.currentTarget.value)}
          placeholder="Search players"
          aria-label="Search players"
        />
        <select
          value={region()}
          onChange={(event) => setSearch({ region: event.currentTarget.value || undefined, page: undefined })}
          aria-label="Filter region"
        >
          <option value="">All regions</option>
          <For each={ALL_REGIONS}>
            {(code) => <option value={code}>{REGION_LABEL[code]}</option>}
          </For>
        </select>
        <select
          value={rank()}
          onChange={(event) => setSearch({ rank: event.currentTarget.value === 'points' ? undefined : event.currentTarget.value, page: undefined })}
          aria-label="Rank by"
        >
          <For each={RANKS}>
            {([value, label]) => <option value={value}>{label}</option>}
          </For>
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
                      <th>Player</th>
                      <th class="num">Points</th>
                      <th class="num">Earnings</th>
                      <th class="num">Day 2</th>
                      <th class="num">Top 8</th>
                      <th class="num">Wins</th>
                    </tr>
                  </thead>
                  <tbody>
                    <For each={data().items || []}>
                      {(player, index) => (
                        <tr>
                          <td><PlaceBadge place={((data().page - 1) * data().limit) + index() + 1} compact /></td>
                          <td>
                            <a href={gameHref(`/marketplace/competitive/players/${player.id}`)}>
                              <Flag cc={player.flag} />
                              {player.name}
                            </a>
                          </td>
                          <td class="num">{Number(player.points || 0).toLocaleString('en-US')}</td>
                          <td class="num">{player.earnings ? money(player.earnings) : '—'}</td>
                          <td class="num">{player.day2 || '—'}</td>
                          <td class="num">{player.top8 || '—'}</td>
                          <td class="num">{player.wins || '—'}</td>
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

function PlayerDetail(props) {
  const res = useAsync(() => [game().id, props.playerId], ([, id]) => fetchCompetitivePlayer(id));

  createEffect(() => res.data()?.player?.name, (name) => {
    document.title = `${name || 'Player'} · Pokoin`;
  });

  return (
    <Show when={!res.loading()} fallback={<div class="page desk comp-page"><CompetitiveNav /><CompLoading /></div>}>
      <Show when={res.data()} fallback={<NotInSnapshot>That player was not found.</NotInSnapshot>}>
        {(payload) => {
          const player = () => payload().player;
          const results = () => payload().results || [];
          return (
            <div class="page desk comp-page">
              <CompetitiveNav />
              <nav class="crumbs">
                <a href={gameHref('/marketplace/competitive/players')}>Rankings</a>
                <span>/</span>
                <span>{player().name}</span>
              </nav>
              <header class="comp-infobox">
                <h1>
                  <Flag cc={player().flag} />
                  {' '}
                  {player().name}
                </h1>
                <p class="muted">
                  {Number(player().points || 0).toLocaleString('en-US')} points
                  {player().earnings ? ` · ${money(player().earnings)}` : ''}
                  {player().wins ? ` · ${player().wins} wins` : ''}
                  {player().top8 ? ` · ${player().top8} Top 8s` : ''}
                  {player().region ? ` · ${player().region}` : ''}
                </p>
              </header>
              <section>
                <h2>Tournament results</h2>
                <Show when={results().length} fallback={<p class="muted">Results are syncing for this player.</p>}>
                  <div class="comp-table-wrap">
                    <table class="comp-table">
                      <thead>
                        <tr>
                          <th>Date</th>
                          <th>#</th>
                          <th>Tournament</th>
                          <th>Deck</th>
                          <th>List</th>
                        </tr>
                      </thead>
                      <tbody>
                        <For each={results()}>
                          {(row) => (
                            <tr>
                              <td>{row.date || '—'}</td>
                              <td>{row.place ? `${row.place}${placeSuffix(row.place)}` : '—'}</td>
                              <td>
                                <Show when={row.tid} fallback={row.tournamentName || '—'}>
                                  <a href={gameHref(`/marketplace/competitive/tournaments/${row.tid}`)}>
                                    {row.tournamentName || row.tid}
                                  </a>
                                </Show>
                              </td>
                              <td>
                                <Show
                                  when={row.deckId}
                                  fallback={<span><Sprite sprites={row.sprites} sprite={row.sprite} />{row.deckName || '—'}</span>}
                                >
                                  <a href={gameHref(`/marketplace/competitive/decks/${row.deckId}`)}>
                                    <Sprite sprites={row.sprites} sprite={row.sprite} />
                                    {row.deckName || row.deckId}
                                  </a>
                                </Show>
                              </td>
                              <td>
                                <Show when={row.list && row.hasList} fallback="—">
                                  <a href={gameHref(`/marketplace/competitive/decklists/${row.list}`)}>List {row.list}</a>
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
            </div>
          );
        }}
      </Show>
    </Show>
  );
}

/** /marketplace/competitive/players[/:playerId]. */
export default function CompetitivePlayers() {
  const params = useParams();
  return (
    <Show when={params.playerId} fallback={<PlayersList />}>
      <PlayerDetail playerId={params.playerId} />
    </Show>
  );
}
