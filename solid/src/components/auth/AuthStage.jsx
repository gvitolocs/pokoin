import { createEffect, createMemo, createSignal, For, onSettled, Show, untrack } from 'solid-js';
import { fetchClientCountry } from '@market/api.js';
import { keepLight } from '@market/auth-calm.js';
import { AUTH_CARDS, authAsset, cardPicture } from '@market/auth-cards.js';
import { keepFitting } from '@market/auth-fit.js';
import { authGreeting } from '@market/auth-greeting.js';
import '@market/auth-stage.css';
import { warmPictures } from '../../lib/auth-warm.js';
import { whenIdle } from '../../lib/idle.js';

const INK = ['#040d34', '#1c3bb0', '#b87400'];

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
  let panel;
  const faces = [];
  const [hello, setHello] = createSignal(null);
  // Read in two places, built once: a second reading would be a second code on the server.
  const side = createMemo(() => props.side || null);

  onSettled(() => {
    let gone = false;
    const undoFit = keepFitting(root, panel);
    const undoLight = keepLight(root);
    // The backs are only seen in the flight; they are there before it starts.
    const undoBacks = whenIdle(() => warmPictures([...new Set(AUTH_CARDS.map((card) => card.back))]));
    props.ref?.({
      root,
      cards: () => faces.map((el, i) => ({ el, back: cardPicture(AUTH_CARDS[i].back) })),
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
      undoFit();
      undoLight();
      undoBacks();
      removeEventListener('pointermove', lean);
    };
  });

  return (
    <div class={['as-page', { 'has-side': Boolean(side()), 'is-saying': Boolean(props.say) }]} ref={root}>
      <div class="as-cards">
        <For each={AUTH_CARDS}>
          {(card, i) => (
            <a class="as-card" href={card.to} data-public-path="1" aria-label={card.name} title={card.name} style={cardStyle(card, i())} ref={(el) => { faces[untrack(i)] = el; }}>
              <i><img src={cardPicture(card.face)} alt="" width={card.wide ? 520 : 400} height={card.wide ? 372 : 558} decoding="async" fetchpriority="low" /></i>
            </a>
          )}
        </For>
      </div>
      <main class={['as-stage', { 'is-hiding': Boolean(props.shy) && !props.say }]}>
        <div class="as-poko"><img src={authAsset('brand/pokoin-mascot.svg')} alt="" /></div>
        <Show when={props.say} fallback={<Greeting hello={hello()} />}>
          <p class={['as-hey as-words', { 'is-bad': props.say.bad }]} role={props.say.bad ? 'alert' : 'status'}>{props.say.text}</p>
        </Show>
        <div class="as-door" ref={panel}>
          {props.children}
          {side()}
        </div>
      </main>
      <a class="as-logo" href="/" aria-label="Pokoin" title="Pokoin"><img src={authAsset('brand/pokoin-logo.svg')} alt="" /></a>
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
