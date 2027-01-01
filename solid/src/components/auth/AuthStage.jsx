import { createEffect, createMemo, createSignal, For, onSettled, Show, untrack } from 'solid-js';
import { fetchClientCountry } from '@market/api.js';
import { authGreeting } from '@market/auth-greeting.js';
import { gameHref } from '@market/game.js';
import '@market/auth-stage.css';

const MASCOT = '/brand/pokoin-mascot.svg';
const INK = ['#040d34', '#1c3bb0', '#b87400'];

/** The floating cards: picture, back, page, glow, and where they hang (percent, turn, tilt, side they fly in from). */
const CARDS = [
  { face: 'c0', back: 'b0', name: 'Charizard ex', to: '/marketplace/en/cards/522754/card-charizard-ex-special-illustration-rare-199-165-151', glow: '#ffb300', at: [9, 25, -13, 18, -320] },
  { face: 'c1', back: 'b1', name: 'Ahri - Nine-Tailed Fox', to: '/marketplace/en/cards/691010/showcase-ahri-nine-tailed-fox-303s-origins', glow: '#4d6dff', at: [24.5, 90, 9, -16, -200] },
  { face: 'c2', back: 'b2', name: 'Nami', to: '/marketplace/en/cards/488992/alternate-art-nami-op01-016a-op-01-romance-dawn', glow: '#58c8f2', at: [8.5, 75, 12, 20, -320] },
  { face: 'c3', back: 'b0', name: 'Umbreon VMAX', to: '/marketplace/en/cards/332906/card-umbreon-vmax-special-illustration-rare-215-203-evolving-skies', glow: '#ffd33d', at: [91.5, 25, 12, -20, 320] },
  { face: 'c4', back: 'b4', name: 'Stitch - Experiment 626', to: '/marketplace/en/cards/666152/enchanted-stitch-experiment-626-220-reign-of-jafar', glow: '#58c8f2', at: [76, 91, -10, 16, 200] },
  { face: 'c5', back: 'b5', name: 'Blue-Eyes White Dragon', to: '/marketplace/en/cards/651996/quarter-century-secret-rare-blue-eyes-white-dragon-000qsec-25th-anniversary-ultimate-kaiba-set', glow: '#ffd33d', at: [91.5, 76, -12, -18, 320] },
  { face: 'c6', back: 'b6', name: 'Traveling Chocobo', to: '/marketplace/en/cards/664358/mythic-traveling-chocobo-551c-final-fantasy-collectors', glow: '#4d6dff', at: [24.5, 7, 7, 14, -120] },
  { face: 'c7', back: 'b7', name: 'Darth Vader - Unstoppable', to: '/marketplace/en/cards/754592/common-darth-vader-unstoppable-777-a-lawless-time-variants', glow: '#ffb300', at: [72, 6.5, -7, -14, 120], wide: 1.3 },
];

const cardStyle = ({ glow, at: [x, y, turn, tilt, from], wide = 1 }, n) => ({
  '--x': `${x}%`, '--t': `${y}%`, '--r': `${turn}deg`, '--ry': `${tilt}deg`, '--fx': from, '--g': glow, '--n': n, '--d': 10 + (n % 4) * 9, '--w': wide,
});

/**
 * The room the sign-in pages happen in: moving light, floating cards, and Poko, who greets in the visitor's language and
 * says every error and notice. `props.say` is `{ text, bad }` or null; `props.shy` makes Poko duck; `props.side` is the
 * gold half; `props.ref` gets `{ root, cards }` for the flight that ends a sign-in.
 */
export default function AuthStage(props) {
  let root;
  const faces = [];
  const [hello, setHello] = createSignal(null);
  // Read in two places, built once: a second reading would be a second code on the server.
  const side = createMemo(() => props.side || null);

  onSettled(() => {
    let gone = false;
    props.ref?.({
      root,
      cards: () => faces.map((el, i) => ({ el, back: `/signin/${CARDS[i].back}.webp` })),
    });
    fetchClientCountry().then((country) => {
      if (!gone) setHello(authGreeting({ country, language: navigator.language }));
    });
    const lean = (event) => {
      if (event.pointerType !== 'mouse') return;
      root.style.setProperty('--mx', ((event.clientX / innerWidth - 0.5) * -2).toFixed(3));
      root.style.setProperty('--my', ((event.clientY / innerHeight - 0.5) * -2).toFixed(3));
    };
    addEventListener('pointermove', lean, { passive: true });
    return () => {
      gone = true;
      removeEventListener('pointermove', lean);
    };
  });

  return (
    <div class={['as-page', { 'has-side': Boolean(side()), 'is-saying': Boolean(props.say) }]} ref={root}>
      <div class="as-sky" aria-hidden="true"><b /><b /><b /><b /></div>
      <div class="as-cards">
        <For each={CARDS}>
          {(card, i) => (
            <a class="as-card" href={gameHref(card.to)} data-public-path="1" aria-label={card.name} title={card.name} style={cardStyle(card, i())} ref={(el) => { faces[untrack(i)] = el; }}>
              <i><img src={`/signin/${card.face}.webp`} alt="" width={card.wide ? 620 : 480} height={card.wide ? 444 : 670} decoding="async" /></i>
            </a>
          )}
        </For>
      </div>
      <main class={['as-stage', { 'is-hiding': Boolean(props.shy) && !props.say }]}>
        <div class="as-poko"><img src={MASCOT} alt="" /></div>
        <Show when={props.say} fallback={<Greeting hello={hello()} />}>
          <p class={['as-hey as-words', { 'is-bad': props.say.bad }]} role={props.say.bad ? 'alert' : 'status'}>{props.say.text}</p>
        </Show>
        <div class="as-door">
          {props.children}
          {side()}
        </div>
      </main>
      <a class="as-logo" href="/" aria-label="Pokoin" title="Pokoin"><img src="/brand/pokoin-logo.svg" alt="" /></a>
    </div>
  );
}

function Greeting(props) {
  return (
    <Show when={props.hello}>
      <div class="as-hey">
        <Show when={props.hello.flag}><img src={props.hello.flag} alt="" /></Show>
        <span aria-label={props.hello.text} lang={props.hello.lang}>
          <For each={[...props.hello.text]}>
            {(letter, i) => <em aria-hidden="true" style={{ '--k': i(), '--q': INK[i() % 3] }}>{letter === ' ' ? '\u00a0' : letter}</em>}
          </For>
        </span>
      </div>
    </Show>
  );
}

/** True while `query` matches. */
export function createMedia(query) {
  const media = typeof matchMedia === 'undefined' ? null : matchMedia(query);
  const [on, setOn] = createSignal(Boolean(media?.matches));
  createEffect(() => query, () => {
    const change = () => setOn(media.matches);
    media?.addEventListener('change', change);
    return () => media?.removeEventListener('change', change);
  });
  return on;
}
