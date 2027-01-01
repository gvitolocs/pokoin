import { createEffect, createSignal, For, Match, onSettled, Show, Switch } from 'solid-js';
import { getJson } from '@market/api.js';
import { isAuthFramed } from '@market/auth-google.js';
import { countryFlag, countryName } from '@market/auth-greeting.js';
import { codeFromHash } from '@market/device-sign-in.js';
import AuthStage from '../components/auth/AuthStage.jsx';
import AuthIcon from '../components/auth/icons.jsx';
import { noindexPage } from '../components/auth/noindex.js';
import { authConfirmed, authUid, authUser, getBearer, loadAuth } from '../stores/auth.js';

const SAID = {
  approved: { icon: 'tick', title: 'Done', text: 'Look at your other screen.' },
  refused: { icon: 'cross', title: 'That was not the number', text: 'Scan the new code on the other screen.' },
  blocked: { icon: 'lock', title: 'Blocked', text: 'Nobody was signed in.' },
  expired: { icon: 'again', title: 'This code has run out', text: 'Scan the new one on the other screen.' },
  busy: { icon: 'again', title: 'Too many tries', text: 'Wait ten minutes, then scan again.' },
  failed: { icon: 'again', title: 'Pokoin could not be reached', text: 'Check your connection, then scan again.' },
  empty: { icon: 'screen', title: 'Sign in with your phone', text: 'Open pokoin.com on your computer and scan the code there.' },
  out: { icon: 'person', title: 'Not signed in here', text: 'Sign in on this phone first, then scan again.' },
};

/**
 * /app/signin, where the QR of the sign-in page leads: a signed-in phone says whether another screen may sign in as this
 * account. The code is read from the address once and taken out of it; it is kept in memory only. Words are used here on
 * purpose: they are what protects somebody who was sent this link.
 */
export default function AppSignIn() {
  const code = codeFromHash(window.location.hash);
  if (window.location.hash) window.history.replaceState(window.history.state, '', window.location.pathname);
  const framed = isAuthFramed();
  const [asked, setAsked] = createSignal(null);
  const [end, setEnd] = createSignal(code ? '' : 'empty');
  const [busy, setBusy] = createSignal(false);
  document.title = 'Sign in with your phone · Pokoin';

  onSettled(() => {
    loadAuth().catch(() => setEnd('failed'));
    return noindexPage();
  });

  async function send(step, body) {
    const bearer = await getBearer();
    if (!bearer) throw Object.assign(new Error('signed out'), { status: 401 });
    return getJson(`/api/device-sign-in/${step}`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${bearer}` },
      body: JSON.stringify({ code, ...body }),
      cache: 'no-store',
    });
  }
  const failure = (err) => ({ 401: 'out', 403: 'out', 410: 'expired', 400: 'expired', 429: 'busy' }[err?.status] || 'failed');

  createEffect(
    () => (framed || !code || !authConfirmed() ? '' : authUid() || 'out'),
    (who) => {
      if (!who || asked() || end()) return;
      if (who === 'out') {
        setEnd('out');
        return;
      }
      send('look', {}).then(setAsked, (err) => setEnd(failure(err)));
    },
  );

  async function answer(body) {
    if (busy() || end()) return;
    setBusy(true);
    try {
      const { state } = await send('answer', body);
      setEnd(body.refuse ? 'blocked' : (state === 'approved' ? 'approved' : 'refused'));
    } catch (err) {
      setEnd(failure(err));
    } finally {
      setBusy(false);
    }
  }

  const me = () => authUser()?.displayName || authUser()?.email || 'your account';

  return (
    <AuthStage>
      <div class="as-form as-ask">
        <Switch>
          <Match when={framed}>
            <a class="as-go as-wide" href="/app/signin" target="_blank" rel="noopener">Open this page on its own</a>
          </Match>
          <Match when={end()}>
            <div class={['as-said', `is-${end()}`]} role="status">
              <span><AuthIcon name={SAID[end()].icon} /></span>
              <h1>{SAID[end()].title}</h1>
              <p>{SAID[end()].text}</p>
            </div>
            <Show when={end() === 'out'}>
              <a class="as-go as-wide" href="/auth?from=%2Fmarketplace">Sign in</a>
            </Show>
          </Match>
          <Match when={!asked()}>
            <div class="as-said" role="status" aria-label="Loading"><span class="as-dots"><i style={{ '--k': 0 }} /><i style={{ '--k': 1 }} /><i style={{ '--k': 2 }} /></span></div>
          </Match>
          <Match when={true}>
            <h1>Sign in on another device?</h1>
            <ul class="as-facts">
              <li><AuthIcon name="person" /><span>{me()}</span></li>
              <li><AuthIcon name="screen" /><span>{asked().browser || 'Browser'}</span></li>
              <li class={{ 'is-far': asked().sameCountry === false }}>
                <Show when={countryFlag(asked().country)} fallback={<AuthIcon name="globe" />}>{(flag) => <img src={flag()} alt="" />}</Show>
                <span>{countryName(asked().country) || 'Unknown country'}</span>
              </li>
            </ul>
            <Show when={asked().sameCountry === false}>
              <p class="as-warn" role="alert">This request comes from another country.</p>
            </Show>
            <p>Tap the number you see on the other screen.</p>
            <div class="as-choices">
              <For each={asked().numbers}>
                {(number) => <button type="button" disabled={busy()} onClick={() => answer({ number })}>{number}</button>}
              </For>
            </div>
            <p class="as-small">Only continue if you are looking at that screen yourself.</p>
            <button class="as-no" type="button" disabled={busy()} onClick={() => answer({ refuse: true })}>It wasn’t me</button>
          </Match>
        </Switch>
      </div>
    </AuthStage>
  );
}
