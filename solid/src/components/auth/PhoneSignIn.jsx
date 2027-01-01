import { createEffect, createMemo, createSignal, For, onSettled, Show } from 'solid-js';
import { getJson } from '@market/api.js';
import { authAsset } from '@market/auth-cards.js';
import { createDeviceSignIn, deviceSignInUrl } from '@market/device-sign-in.js';
import { encodeQr } from '@market/qr.js';
import { qrArtSvg } from '@market/qr-art.js';
import AuthIcon from './icons.jsx';

const DIGITS = Array.from({ length: 20 }, (_, i) => i % 10);
const CONFETTI = Array.from({ length: 26 }, (_, i) => {
  const angle = (i / 26) * Math.PI * 2;
  const reach = 130 + (i % 4) * 42;
  return {
    '--q': ['#040d34', '#fff', '#2c4fd0', '#58c8f2', '#fff6cf', '#14309c'][i % 6],
    '--bx': (Math.cos(angle) * reach).toFixed(1),
    '--by': (Math.sin(angle) * reach).toFixed(1),
  };
});

const post = (step, body) => getJson(`/api/device-sign-in/${step}`, {
  method: 'POST',
  headers: { 'Content-Type': 'application/json' },
  body: JSON.stringify(body),
  cache: 'no-store',
});

const origin = () => (/(^|\.)pokoin\.com$/.test(location.hostname) ? 'https://pokoin.com' : location.origin);

/**
 * The gold half of the sign-in page: a QR for a phone that is already signed in, and the number to tap there. Nothing that
 * fails here reaches the form beside it. `props.active` turns it off; `props.onToken(customToken)` signs in.
 */
export default function PhoneSignIn(props) {
  const [view, setView] = createSignal({ phase: 'off', code: '', number: 0, lifeMs: 90000, turned: 0 });
  const machine = createDeviceSignIn({ post, onChange: setView, onToken: (token) => props.onToken(token) });

  onSettled(() => {
    const seen = () => machine.setVisible(!document.hidden);
    const here = () => machine.touch();
    seen();
    document.addEventListener('visibilitychange', seen);
    for (const name of ['pointermove', 'pointerdown', 'keydown']) addEventListener(name, here, { passive: true });
    return () => {
      machine.stop();
      document.removeEventListener('visibilitychange', seen);
      for (const name of ['pointermove', 'pointerdown', 'keydown']) removeEventListener(name, here);
    };
  });
  createEffect(() => Boolean(props.active), (active) => {
    if (active) machine.start();
    else if (machine.state().phase !== 'approved') machine.stop();
  });

  const art = createMemo(() => {
    const code = view().code;
    if (!code) return null;
    const qr = encodeQr(deviceSignInUrl(code, origin()), { ecc: 'H' });
    return { size: qr.size, svg: qrArtSvg(qr, 'url(#as-ink)') };
  });
  const step = () => ({ seen: '1', approved: '2' }[view().phase] || '0');
  const asleep = () => view().phase === 'idle' || view().phase === 'failed';
  const label = () => (asleep() ? 'Show a new code' : 'Scan this code with a phone that is signed in to Pokoin');

  return (
    <section class="as-phone" data-s={step()} aria-label="Sign in with your phone">
      <button type="button" class={['as-qr', { 'is-asleep': asleep() }]} aria-label={label()} title={label()} onClick={() => machine.press()}>
        <svg class="as-ring" viewBox="0 0 276 276" aria-hidden="true">
          <rect class="as-track" x="3" y="3" width="270" height="270" rx="48" />
          <Show when={view().code} keyed>
            {() => <rect class="as-left" x="3" y="3" width="270" height="270" rx="48" pathLength="100" style={{ 'animation-duration': `${view().lifeMs}ms` }} />}
          </Show>
        </svg>
        <span class="as-beam" />
        <Show when={art()} keyed>
          {(drawn) => (
            <svg class="as-mods" viewBox={`0 0 ${drawn.size} ${drawn.size}`} aria-hidden="true">
              <defs>
                <linearGradient id="as-ink" x1="0" y1="0" x2={drawn.size} y2={drawn.size} gradientUnits="userSpaceOnUse">
                  <stop offset="0" stop-color="#040d34" /><stop offset="1" stop-color="#14309c" />
                </linearGradient>
              </defs>
              <g innerHTML={drawn.svg} />
            </svg>
          )}
        </Show>
        <span class="as-mid"><img src={authAsset('brand/pokoin-mascot.svg')} alt="" /></span>
        <span class="as-state as-seen"><AuthIcon name="phoneTick" /></span>
        <span class="as-state as-done"><AuthIcon name="tick" /></span>
        <span class="as-state as-wake"><AuthIcon name="again" /></span>
      </button>
      <div class={['as-num', { 'is-off': !view().code && view().phase !== 'loading' }]} role="img" aria-label={`The number to tap on your phone: ${view().number || ''}`}>
        <For each={[0, 1]}>
          {(place) => (
            <s><b style={{ transform: `translateY(${-70 * (view().number ? 10 + Number(String(view().number)[place]) : 0)}px)` }}>
              <For each={DIGITS}>{(digit) => <i>{digit}</i>}</For>
            </b></s>
          )}
        </For>
      </div>
      <For each={CONFETTI}>{(style) => <span class="as-bit" style={style} />}</For>
    </section>
  );
}
