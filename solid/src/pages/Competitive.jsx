import { For, Show } from 'solid-js';
import {
  FORMAT,
  fetchCompetitiveOverview,
  scanUrl,
} from '@market/competitive.js';
import CardArt from '../components/CardArt.jsx';
import CompetitiveNav, { CompLoading, Flag, Sprite, useAsync } from '../components/CompetitiveNav.jsx';
import { DeskPanel } from '../components/Desk.jsx';
import { gameHref } from '@market/game.js';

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
          {props.event.winner ? ` · ${props.event.winner}` : ''}
        </small>
      </span>
      <Show when={props.event.winnerSprites?.length}>
        <Sprite sprites={props.event.winnerSprites} />
      </Show>
      <Show when={props.event.format}>
        <CardArt class="comp-badge" src={FORMAT(props.event.format)} alt="" fallback="hide" />
      </Show>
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

/** /marketplace/competitive: live Limitless competitive overview. */
export default function Competitive() {
  const res = useAsync(() => true, () => fetchCompetitiveOverview());

  document.title = 'Competitive · Pokoin';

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
                  {' · '}
                  <strong>{Number(ov().counts.cityLeagues || 0).toLocaleString('en-US')}</strong> city leagues
                  {' · '}
                  <strong>{Number(ov().counts.decks || 0).toLocaleString('en-US')}</strong> archetypes
                  {' · '}
                  <strong>{Number(ov().counts.players || 0).toLocaleString('en-US')}</strong> ranked players
                  <Show when={Number(ov().counts.decklists || 0) > 0}>
                    {' · '}
                    <strong>{Number(ov().counts.decklists || 0).toLocaleString('en-US')}</strong> decklists
                  </Show>
                </p>
              </div>
            </Show>

            <section>
              <div class="carousel-head">
                <h2>Top decks ({ov().format || 'Standard'})</h2>
                <a class="see-all" href={gameHref('/marketplace/competitive/decks')}>All decks</a>
              </div>
              <div class="comp-leaders">
                <For each={topDecks()}>
                  {(deck, index) => {
                    const heroSrc = deck.heroScanUrl || scanUrl(deck.set, deck.num);
                    const feat = deck.featured;
                    const label = feat?.line
                      ? `Featured · ${feat.line}`
                      : (feat?.event ? `Featured · ${feat.place || ''} ${feat.event} — ${feat.player || ''}` : '');
                    return (
                      <article class="comp-leader">
                        <a href={gameHref(`/marketplace/competitive/decks/${deck.id}`)}>
                          <Show when={heroSrc} fallback={<Sprite deck={deck} />}>
                            <CardArt src={heroSrc} alt={deck.name} />
                          </Show>
                          <strong>{index() + 1}. {deck.short || deck.name}</strong>
                          <em>{Number(deck.share || 0).toFixed(2)}%</em>
                        </a>
                        <Show when={label}>
                          <Show
                            when={feat?.list}
                            fallback={<span class="comp-feat">{label}</span>}
                          >
                            <a class="comp-feat" href={gameHref(`/marketplace/competitive/decklists/${feat.list}`)}>{label}</a>
                          </Show>
                        </Show>
                      </article>
                    );
                  }}
                </For>
              </div>
            </section>

            <div class="comp-split">
              <EventPanel
                title="Recent tournaments"
                more="All completed"
                href="/marketplace/competitive/tournaments"
                events={ov().recentTournaments}
              />
              <EventPanel
                title="Upcoming tournaments"
                more="All upcoming"
                href="/marketplace/competitive/tournaments?tab=upcoming"
                events={ov().upcomingTournaments}
              />
            </div>

            <EventPanel
              title="Japanese City Leagues"
              more="All city leagues"
              href="/marketplace/competitive/tournaments?tab=city"
              events={ov().cityLeagues}
            />
          </>
        )}
      </Show>
    </div>
  );
}
