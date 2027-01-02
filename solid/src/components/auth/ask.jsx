import { For, Show } from 'solid-js';
import { getJson } from '@market/api.js';
import { countryFlag, countryName } from '@market/auth-greeting.js';
import { codeFromHash } from '@market/device-sign-in.js';
import AuthIcon from './icons.jsx';
import { getBearer } from '../../stores/auth.js';

/**
 * The parts every "somebody asks, you decide" page shares: the code that came in the address, the calls it is answered
 * with, and the few blocks a person reads before tapping. Words are used here on purpose — they are what protects somebody
 * who was sent a link.
 */

/** The code of this visit, read once and taken out of the address, so it stops being in the history and the screen. */
export function takeHashCode() {
  const code = codeFromHash(window.location.hash);
  if (window.location.hash) window.history.replaceState(window.history.state, '', window.location.pathname);
  return code;
}

/** One step of an ask, signed as this account and about this code. Throws `status: 401` when nobody is signed in. */
export async function askSend(path, code, body) {
  const bearer = await getBearer();
  if (!bearer) throw Object.assign(new Error('signed out'), { status: 401 });
  return getJson(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${bearer}` },
    body: JSON.stringify({ code, ...body }),
    cache: 'no-store',
  });
}

/** What a call that came back wrong means to the person reading it. */
export function askFailure(err) {
  return { 401: 'out', 403: 'out', 410: 'expired', 400: 'expired', 429: 'busy' }[err?.status] || 'failed';
}

/** Inside another page there is no saying yes to anything: the link has to open on its own. */
export function Framed(props) {
  return <a class="as-go as-wide" href={props.href} target="_blank" rel="noopener">Open this page on its own</a>;
}

/** The one answer a page ends on: an icon, a word, what to do next. `mark` draws a tick over the icon. */
export function Said(props) {
  return (
    <div class={['as-said', `is-${props.state}`]} role="status">
      <span>
        <AuthIcon name={props.icon} />
        <Show when={props.mark}><i class="as-mark"><AuthIcon name="tick" /></i></Show>
      </span>
      <h1>{props.title}</h1>
      <p>{props.text}</p>
    </div>
  );
}

export function Dots() {
  return (
    <div class="as-said" role="status" aria-label="Loading">
      <span class="as-dots"><i style={{ '--k': 0 }} /><i style={{ '--k': 1 }} /><i style={{ '--k': 2 }} /></span>
    </div>
  );
}

/** What was asked, who by and from where, in three lines of icons. */
export function Facts(props) {
  return (
    <ul class="as-facts">
      <li><AuthIcon name="person" /><span>{props.me}</span></li>
      <li><AuthIcon name={props.toolIcon} /><span>{props.tool}</span></li>
      <li class={{ 'is-far': props.sameCountry === false }}>
        <Show when={countryFlag(props.country)} fallback={<AuthIcon name="globe" />}>{(flag) => <img src={flag()} alt="" />}</Show>
        <span>{countryName(props.country) || 'Unknown country'}</span>
      </li>
    </ul>
  );
}

/** The number to tap, as large as the page can make it. */
export function Numbers(props) {
  return (
    <div class="as-choices" role="group" aria-label={props.label}>
      <For each={props.numbers}>
        {(number) => <button type="button" disabled={props.busy} onClick={() => props.onPick(number)}>{number}</button>}
      </For>
    </div>
  );
}
