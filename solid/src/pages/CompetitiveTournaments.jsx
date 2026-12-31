import { createEffect, createSignal, For, Match, Show, Switch } from 'solid-js';
import { useParams, useSearchParams } from '@solidjs/router';
import {
  ALL_FORMATS,
  ALL_REGIONS,
  ALL_TYPES,
  cleanFormatLabel,
  FORMAT,
  FORMAT_LABEL,
  REGION_LABEL,
  TYPE_LABEL,
  fetchCompetitiveTournament,
  fetchCompetitiveTournaments,
  isLimitlessSourceUrl,
  limitlessUrl,
  shareTierClass,
} from '@market/competitive.js';
import CardArt from '../components/CardArt.jsx';
import CompetitiveNav, { CompLoading, Flag, NotInSnapshot, Pager, PlaceBadge, Sprite, useAsync } from '../components/CompetitiveNav.jsx';
import { DeskPanel, EmptyDesk } from '../components/Desk.jsx';
import { game, gameHref, isPokemonGame } from '@market/game.js';

const TABS = [
  { id: 'completed', label: 'Completed' },
  { id: 'upcoming', label: 'Upcoming' },
  { id: 'city', label: 'City Leagues' },
];

const VIEWS = [
  { id: 'standings', label: 'Standings' },
  { id: 'decklists', label: 'Decklists' },
  { id: 'meta', label: 'Metagame' },
];

function toggleIn(set, value) {
  const next = new Set(set);
  if (next.has(value)) next.delete(value);
  else next.add(value);
  return next;
}

function TournamentTable(props) {
  return (
    <Show when={(props.rows || []).length} fallback={<EmptyDesk title="No events" lede="Try adjusting your filters or search." />}>
      <DeskPanel flush>
        <div class="comp-table-wrap">
          <table class="comp-table">
            <thead>
              <tr>
                <th>Date</th>
                <th>Country</th>
                <th>Name</th>
                <th> </th>
                <th class="num">Players</th>
                <Show when={props.winner}><th>Winner</th></Show>
              </tr>
            </thead>
            <tbody>
              <For each={props.rows}>
                {(event) => (
                  <tr>
                    <td>{event.date}</td>
                    <td><Flag cc={event.country} /></td>
                    <td>
                      <a href={gameHref(`/marketplace/competitive/tournaments/${event.id}`)}>{event.name}</a>
                    </td>
                    <td>
                      <Show when={event.format}>
                        <Show when={isPokemonGame()} fallback={<Show when={cleanFormatLabel(event.formatLabel) || cleanFormatLabel(event.format)}><span class="comp-format-pill">{cleanFormatLabel(event.formatLabel) || cleanFormatLabel(event.format)}</span></Show>}><CardArt class="comp-format" src={FORMAT(event.format)} alt={event.format} fallback="hide" /></Show>
                      </Show>
                    </td>
                    <td class="num">{event.players ? Number(event.players).toLocaleString('en-US') : '—'}</td>
                    <Show when={props.winner}>
                      <td>
                        <Show
                          when={event.winner || event.winnerSprites?.length}
                          fallback="—"
                        >
                          <span class="comp-winner">
                            <Flag cc={event.winnerFlag} />
                            <Sprite sprites={event.winnerSprites} />
                            <Show when={event.winnerId} fallback={event.winner || ''}>
                              <a href={gameHref(`/marketplace/competitive/players/${event.winnerId}`)}>{event.winner}</a>
                            </Show>
                          </span>
                        </Show>
                      </td>
                    </Show>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </div>
      </DeskPanel>
    </Show>
  );
}

function FilterSet(props) {
  return (
    <fieldset>
      <legend>{props.legend}</legend>
      <For each={props.all}>
        {(value) => (
          <label>
            <input
              type="checkbox"
              checked={props.picked.has(value)}
              onChange={() => props.onPick(toggleIn(props.picked, value))}
            />
            {props.labels[value]}
          </label>
        )}
      </For>
    </fieldset>
  );
}

function TournamentList() {
  const [search, setSearch] = useSearchParams();
  const tab = () => String(search.tab || 'completed');
  const page = () => Math.max(1, parseInt(search.page || '1', 10) || 1);
  const [open, setOpen] = createSignal(false);
  const [queryInput, setQueryInput] = createSignal(String(search.q || ''));
  const [types, setTypes] = createSignal(new Set(ALL_TYPES));
  const [formats, setFormats] = createSignal(new Set(ALL_FORMATS));
  const [regions, setRegions] = createSignal(new Set(ALL_REGIONS));

  document.title = 'Tournaments · Pokoin';

  const res = useAsync(
    () => ({ game: game().id,
      tab: tab(),
      q: String(search.q || ''),
      page: page(),
      types: tab() === 'completed' ? [...types()] : undefined,
      formats: tab() === 'completed' ? [...formats()] : undefined,
      regions: tab() === 'completed' ? [...regions()] : undefined,
      limit: 50,
    }),
    fetchCompetitiveTournaments,
  );

  const filtered = () => types().size < ALL_TYPES.length
    || formats().size < ALL_FORMATS.length
    || regions().size < ALL_REGIONS.length;

  return (
    <div class="page desk comp-page">
      <CompetitiveNav />
      <nav class="comp-tabs" aria-label="Tournament lists">
        <For each={isPokemonGame() ? TABS : TABS.filter((t) => t.id !== 'city')}>
          {(row) => (
            <button
              type="button"
              class={{ on: tab() === row.id }}
              onClick={() => setSearch({ tab: row.id === 'completed' ? undefined : row.id, page: undefined })}
            >
              {row.label}
            </button>
          )}
        </For>
      </nav>
      <form
        class="shop-toolbar"
        onSubmit={(event) => {
          event.preventDefault();
          setSearch({ q: queryInput().trim() || undefined, page: undefined });
        }}
      >
        <p class="result-count">
          <strong>{Number(res.data()?.total || 0).toLocaleString('en-US')}</strong> events
        </p>
        <input
          class="shop-search"
          value={queryInput()}
          onInput={(event) => setQueryInput(event.currentTarget.value)}
          placeholder="Search tournaments, cities, winners"
          aria-label="Search tournaments"
        />
        <Show when={tab() === 'completed'}>
          <button type="button" class="btn" onClick={() => setOpen((v) => !v)}>
            {open() ? 'Hide filters' : (filtered() ? 'Filters (active)' : 'Filter')}
          </button>
        </Show>
      </form>
      <Show when={tab() === 'completed' && open()}>
        <div class="comp-filters">
          <FilterSet legend="Type" all={ALL_TYPES} picked={types()} onPick={(v) => { setTypes(v); setSearch({ page: undefined }); }} labels={TYPE_LABEL} />
          <FilterSet legend="Format" all={ALL_FORMATS} picked={formats()} onPick={(v) => { setFormats(v); setSearch({ page: undefined }); }} labels={FORMAT_LABEL} />
          <FilterSet legend="Region" all={ALL_REGIONS} picked={regions()} onPick={(v) => { setRegions(v); setSearch({ page: undefined }); }} labels={REGION_LABEL} />
        </div>
      </Show>
      <Show when={res.data()} fallback={<CompLoading />}>
        {(data) => (
          <>
            <TournamentTable rows={data().items} winner={tab() !== 'upcoming'} />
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

function PlayerCell(props) {
  return (
    <span class="comp-winner">
      <Flag cc={props.row.flag} />
      <Show when={props.row.playerId && !String(props.row.playerId).startsWith('jp-')} fallback={props.row.player}>
        <a href={gameHref(`/marketplace/competitive/players/${props.row.playerId}`)}>{props.row.player}</a>
      </Show>
    </span>
  );
}

function TournamentDetail(props) {
  const [search, setSearch] = useSearchParams();
  const view = () => String(search.view || 'standings');
  const res = useAsync(() => [game().id, props.id], ([, id]) => fetchCompetitiveTournament(id, 256));

  createEffect(() => res.data()?.tournament?.name, (name) => {
    document.title = `${name || 'Tournament'} · Pokoin`;
  });

  return (
    <Show when={!res.loading()} fallback={<div class="page desk comp-page"><CompetitiveNav /><CompLoading /></div>}>
      <Show when={res.data()} fallback={<NotInSnapshot>That tournament was not found.</NotInSnapshot>}>
        {(payload) => {
          const event = () => payload().tournament;
          const standings = () => payload().standings || [];
          const decklists = () => payload().decklists || [];
          const meta = () => payload().meta || [];
          const notStarted = () => event().status === 'upcoming';
          const validSourceUrl = () => (isLimitlessSourceUrl(event().sourceUrl) ? String(event().sourceUrl).trim() : '');
          const formatText = () => cleanFormatLabel(event().formatLabel) || cleanFormatLabel(event().format);
          return (
            <div class="page desk comp-page">
              <CompetitiveNav sourceUrl={validSourceUrl()} />
              <nav class="crumbs">
                <a href={gameHref('/marketplace/competitive/tournaments')}>Tournaments</a>
                <span>/</span>
                <span>{event().name}</span>
              </nav>
              <header class="comp-infobox">
                <h1>
                  <Flag cc={event().country} />
                  {' '}
                  {event().name}
                </h1>
                <p class="muted">
                  {event().date}
                  {event().players ? ` · ${Number(event().players).toLocaleString('en-US')} players` : ''}
                  {formatText() ? ` · ${formatText()}` : ''}
                  {event().shop ? ` · ${event().shop}` : ''}
                  <Show when={validSourceUrl()}>
                    {' · '}
                    <a
                      class="deck-source-link"
                      href={validSourceUrl()}
                      target="_blank"
                      rel="noopener noreferrer"
                    >
                      Limitless ↗
                    </a>
                  </Show>
                </p>
              </header>
              <nav class="comp-tabs" aria-label="Tournament views">
                <For each={VIEWS}>
                  {(row) => (
                    <button
                      type="button"
                      class={{ on: view() === row.id }}
                      onClick={() => setSearch({ view: row.id === 'standings' ? undefined : row.id })}
                    >
                      {row.label}
                    </button>
                  )}
                </For>
              </nav>
              <Switch>
                <Match when={view() === 'decklists'}>
                  <Show
                    when={decklists().length}
                    fallback={(
                      <p class="muted">
                        Decklists for this event are still syncing from{' '}
                        <a
                          class="comp-source-link"
                          href={limitlessUrl(event().sourceUrl, game().id)}
                          target="_blank"
                          rel="noopener noreferrer"
                        >
                          Limitless
                        </a>
                        .
                      </p>
                    )}
                  >
                    <div class="comp-table-wrap">
                      <table class="comp-table">
                        <thead>
                          <tr>
                            <th>#</th>
                            <th>Player</th>
                            <th>Deck</th>
                          </tr>
                        </thead>
                        <tbody>
                          <For each={decklists()}>
                            {(row) => (
                              <tr>
                                <td>{row.place || '—'}</td>
                                <td><PlayerCell row={row} /></td>
                                <td>
                                  <a href={gameHref(`/marketplace/competitive/decklists/${row.id}`)}>
                                    <Sprite sprites={row.sprites} sprite={row.sprite} />
                                    {row.deckName || 'Decklist'}
                                  </a>
                                </td>
                              </tr>
                            )}
                          </For>
                        </tbody>
                      </table>
                    </div>
                  </Show>
                </Match>
                <Match when={view() === 'meta'}>
                  <Show
                    when={meta().length}
                    fallback={<p class="muted">{notStarted() ? 'This tournament has not started yet.' : 'Standings are still syncing for this event.'}</p>}
                  >
                    <div class="comp-table-wrap">
                      <table class="comp-table">
                        <thead>
                          <tr>
                            <th>Deck</th>
                            <th class="num">Count</th>
                            <th>Share</th>
                          </tr>
                        </thead>
                        <tbody>
                          <For each={meta()}>
                            {(row) => (
                              <tr>
                                <td>
                                  <Show when={row.deckId} fallback={<span><Sprite sprites={row.sprites} sprite={row.sprite} />{row.deckName || 'Other'}</span>}>
                                    <a href={gameHref(`/marketplace/competitive/decks/${row.deckId}`)}>
                                      <Sprite sprites={row.sprites} sprite={row.sprite} />
                                      {row.deckName || row.deckId}
                                    </a>
                                  </Show>
                                </td>
                                <td class="num">{row.count}</td>
                                <td>
                                  <span class={`comp-share ${shareTierClass(row.share)}`}>
                                    <span class="comp-share-num">{Number(row.share || 0).toFixed(1)}%</span>
                                    <span class="share-bar"><i style={{ width: `${Math.min(100, Number(row.share || 0))}%` }} /></span>
                                  </span>
                                </td>
                              </tr>
                            )}
                          </For>
                        </tbody>
                      </table>
                    </div>
                  </Show>
                </Match>
                <Match when={view() === 'standings'}>
                  <Show
                    when={standings().length}
                    fallback={<p class="muted">{notStarted() ? 'This tournament has not started yet.' : 'Standings are still syncing for this event.'}</p>}
                  >
                    <div class="comp-table-wrap">
                      <table class="comp-table">
                        <thead>
                          <tr>
                            <th>#</th>
                            <th>Player</th>
                            <th>Deck</th>
                            <th>List</th>
                          </tr>
                        </thead>
                        <tbody>
                          <For each={standings()}>
                            {(row) => (
                              <tr>
                                <td><PlaceBadge place={row.place} compact /></td>
                                <td><PlayerCell row={row} /></td>
                                <td>
                                  <Show
                                    when={row.deck}
                                    fallback={<span><Sprite sprites={row.sprites} sprite={row.sprite} />{row.deckName || '—'}</span>}
                                  >
                                    <a href={gameHref(`/marketplace/competitive/decks/${row.deck}`)}>
                                      <Sprite sprites={row.sprites} sprite={row.sprite} />
                                      {row.deckName || row.deck}
                                    </a>
                                  </Show>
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
                </Match>
              </Switch>
            </div>
          );
        }}
      </Show>
    </Show>
  );
}

/** /marketplace/competitive/tournaments[/:id]. */
export default function CompetitiveTournaments() {
  const params = useParams();
  return (
    <Show when={params.id} fallback={<TournamentList />}>
      <TournamentDetail id={params.id} />
    </Show>
  );
}
