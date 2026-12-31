import { createEffect, For, Show } from 'solid-js';
import {
  cleanFormatLabel,
  leadersLieDown,
  FORMAT,
  fetchCompetitiveOverview,
  parseFeaturedResult,
  scanUrl,
  shareTierClass,
} from '@market/competitive.js';
import CardArt from '../components/CardArt.jsx';
import CompetitiveNav, { CompLoading, Flag, PlaceBadge, Sprite, useAsync } from '../components/CompetitiveNav.jsx';
import { DeskPanel } from '../components/Desk.jsx';
import { game, gameHref, isPokemonGame } from '@market/game.js';

function FormatBadge(props) {
  const label = () => cleanFormatLabel(props.formatLabel) || cleanFormatLabel(props.format);
  return (
    <Show when={props.format || label()}>
      <Show
        when={isPokemonGame()}
        fallback={<Show when={label()}><span class="comp-format-pill">{label()}</span></Show>}
      >
        <CardArt class="comp-badge" src={FORMAT(props.format)} alt="" fallback="hide" />
      </Show>
    </Show>
  );
}

/** Newest-first by event date; undated events fall to the bottom in given order. */
function sortEventsNewest(events) {
  return (events || [])
    .map((event, i) => ({ event, i, t: Date.parse(String(event?.iso || '')) }))
    .sort((a, b) => {
      const at = Number.isFinite(a.t) ? a.t : -Infinity;
      const bt = Number.isFinite(b.t) ? b.t : -Infinity;
      return bt - at || a.i - b.i;
    })
    .map((x) => x.event);
}

function EventRow(props) {
  return (
    <a class="event-row" href={gameHref(`/marketplace/competitive/tournaments/${props.event.id}`)}>
      <span>
        <strong>
          <Flag cc={props.event.country} />
          {' '}
          {props.event.name}
        </strong>
        <small>
          {props.event.date}
          {props.event.players ? ` · ${props.event.players.toLocaleString('en-US')} players` : ''}
          <Show when={props.event.winner}>
            {' · '}
            <Flag cc={props.event.winnerFlag} />
            <span class="comp-winner-name">{props.event.winner}</span>
          </Show>
        </small>
      </span>
      <Show when={props.event.winnerSprites?.length}>
        <Sprite sprites={props.event.winnerSprites} />
      </Show>
      <FormatBadge format={props.event.format} formatLabel={props.event.formatLabel} />
    </a>
  );
}

function EventPanel(props) {
  return (
    <DeskPanel flush title={props.title} extra={<a class="see-all" href={gameHref(props.href)}>{props.more}</a>}>
      <div class="event-list">
        <Show when={(props.events || []).length} fallback={<p class="muted" style={{ padding: '1rem' }}>No events yet.</p>}>
          <For each={props.events}>{(event) => <EventRow event={event} />}</For>
        </Show>
      </div>
    </DeskPanel>
  );
}

function FeaturedLine(props) {
  const info = () => props.info;
  return (
    <>
      <span class="comp-feat-meta">
        <Show when={info().place}>
          <PlaceBadge place={info().place} label={`${info().placeLabel} Place`} />
        </Show>
        <Flag cc={info().flag} />
      </span>
      <Show when={info().event}>
        <span class="comp-feat-event">{info().event}</span>
      </Show>
      <Show when={info().player}>
        <span class="comp-feat-player">{info().player}</span>
      </Show>
    </>
  );
}

/** /marketplace/competitive: live Limitless competitive overview for all supported TCGs. */
export default function Competitive() {
  const activeGame = () => game();
  const res = useAsync(() => activeGame().id, () => fetchCompetitiveOverview());

  createEffect(() => activeGame().name, (name) => {
    document.title = isPokemonGame() ? 'Competitive · Pokoin' : `${name} Competitive · Pokoin`;
  });

  const topDecks = () => (res.data()?.topDecks || []).slice(0, 6);

  return (
    <div class="page desk comp-page">
      <CompetitiveNav />
      <Show when={res.error()}>
        <p class="status error">Could not load competitive data. Please refresh in a moment.</p>
      </Show>
      <Show when={res.data()} fallback={<CompLoading />}>
        {(ov) => (
          <>
            <Show when={ov().counts}>
              <div class="shop-toolbar">
                <p class="result-count">
                  <strong>{Number(ov().counts.tournaments || 0).toLocaleString('en-US')}</strong> tournaments
                  <Show when={Number(ov().counts.cityLeagues || 0) > 0}>
                    {' · '}
                    <strong>{Number(ov().counts.cityLeagues || 0).toLocaleString('en-US')}</strong> city leagues
                  </Show>
                  <Show when={Number(ov().counts.decks || 0) > 0}>
                    {' · '}
                    <strong>{Number(ov().counts.decks || 0).toLocaleString('en-US')}</strong> archetypes
                  </Show>
                  <Show when={Number(ov().counts.players || 0) > 0}>
                    {' · '}
                    <strong>{Number(ov().counts.players || 0).toLocaleString('en-US')}</strong> ranked players
                  </Show>
                  <Show when={Number(ov().counts.decklists || 0) > 0}>
                    {' · '}
                    <strong>{Number(ov().counts.decklists || 0).toLocaleString('en-US')}</strong> decklists
                  </Show>
                  <Show when={Number(ov().counts.cards || 0) > 0}>
                    {' · '}
                    <strong>{Number(ov().counts.cards || 0).toLocaleString('en-US')}</strong> cards
                  </Show>
                </p>
              </div>
            </Show>

            <Show when={topDecks().length}>
              <section>
                <div class="carousel-head">
                  <h2>Top decks ({ov().format || 'Standard'})</h2>
                  <a class="see-all" href={gameHref('/marketplace/competitive/decks')}>All decks</a>
                </div>
                <div class={['comp-leaders', { 'is-landscape': leadersLieDown(game().id) }]}>
                  <For each={topDecks()}>
                    {(deck, index) => {
                      const rank = () => index() + 1;
                      const heroSrc = deck.heroScanUrl || (isPokemonGame() ? scanUrl(deck.set, deck.num) : '');
                      const feat = parseFeaturedResult(deck.featured);
                      return (
                        <article class="comp-leader">
                          <a href={gameHref(`/marketplace/competitive/decks/${deck.id}`)}>
                            <Show
                              when={heroSrc}
                              fallback={(
                                <div class="comp-leader-fallback">
                                  <Sprite deck={deck} />
                                  <span>{deck.short || deck.name}</span>
                                </div>
                              )}
                            >
                              <CardArt src={heroSrc} alt={deck.name} />
                            </Show>
                            <strong class="comp-leader-title">
                              <PlaceBadge place={rank()} label={String(rank())} compact />
                              <span>{deck.short || deck.name}</span>
                            </strong>
                            <em class={`comp-leader-share ${shareTierClass(deck.share)}`}>
                              {Number(deck.share || 0).toFixed(2)}%
                            </em>
                          </a>
                          <Show when={feat}>
                            <Show
                              when={feat.list}
                              fallback={<div class="comp-feat"><FeaturedLine info={feat} /></div>}
                            >
                              <a class="comp-feat" href={gameHref(`/marketplace/competitive/decklists/${feat.list}`)}>
                                <FeaturedLine info={feat} />
                              </a>
                            </Show>
                          </Show>
                        </article>
                      );
                    }}
                  </For>
                </div>
              </section>
            </Show>

            <div class="comp-split">
              <EventPanel
                title="Recent tournaments"
                more="All completed"
                href="/marketplace/competitive/tournaments"
                events={sortEventsNewest(ov().recentTournaments)}
              />
              <EventPanel
                title="Upcoming tournaments"
                more="All upcoming"
                href="/marketplace/competitive/tournaments?tab=upcoming"
                events={ov().upcomingTournaments}
              />
            </div>

            <Show when={(ov().cityLeagues || []).length > 0}>
              <EventPanel
                title="Japanese City Leagues"
                more="All city leagues"
                href="/marketplace/competitive/tournaments?tab=city"
                events={ov().cityLeagues}
              />
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}
