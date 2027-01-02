import { createEffect, createSignal, Match, onSettled, Show, Switch } from 'solid-js';
import { isAuthFramed } from '@market/auth-google.js';
import { Dots, Facts, Framed, Numbers, Said, askFailure, askSend, takeHashCode } from '../components/auth/ask.jsx';
import AuthStage from '../components/auth/AuthStage.jsx';
import { noindexPage } from '../components/auth/noindex.js';
import { authConfirmed, authUid, authUser, loadAuth } from '../stores/auth.js';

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
  const code = takeHashCode();
  const framed = isAuthFramed();
  const [asked, setAsked] = createSignal(null);
  const [end, setEnd] = createSignal(code ? '' : 'empty');
  const [busy, setBusy] = createSignal(false);
  document.title = 'Sign in with your phone · Pokoin';

  onSettled(() => {
    loadAuth().catch(() => setEnd('failed'));
    return noindexPage();
  });

  const send = (step, body) => askSend(`/api/device-sign-in/${step}`, code, body);

  createEffect(
    () => (framed || !code || !authConfirmed() ? '' : authUid() || 'out'),
    (who) => {
      if (!who || asked() || end()) return;
      if (who === 'out') {
        setEnd('out');
        return;
      }
      send('look', {}).then(setAsked, (err) => setEnd(askFailure(err)));
    },
  );

  async function answer(body) {
    if (busy() || end()) return;
    setBusy(true);
    try {
      const { state } = await send('answer', body);
      setEnd(body.refuse ? 'blocked' : (state === 'approved' ? 'approved' : 'refused'));
    } catch (err) {
      setEnd(askFailure(err));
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
            <Framed href="/app/signin" />
          </Match>
          <Match when={end()}>
            <Said state={end()} icon={SAID[end()].icon} title={SAID[end()].title} text={SAID[end()].text} />
            <Show when={end() === 'out'}>
              <a class="as-go as-wide" href="/auth?from=%2Fmarketplace">Sign in</a>
            </Show>
          </Match>
          <Match when={!asked()}>
            <Dots />
          </Match>
          <Match when={true}>
            <h1>Sign in on another device?</h1>
            <Facts me={me()} toolIcon="screen" tool={asked().browser || 'Browser'} country={asked().country} sameCountry={asked().sameCountry} />
            <Show when={asked().sameCountry === false}>
              <p class="as-warn" role="alert">This request comes from another country.</p>
            </Show>
            <p>Tap the number you see on the other screen.</p>
            <Numbers numbers={asked().numbers} busy={busy()} label="The number on the other screen" onPick={(number) => answer({ number })} />
            <p class="as-small">Only continue if you are looking at that screen yourself.</p>
            <button class="as-no" type="button" disabled={busy()} onClick={() => answer({ refuse: true })}>It wasn’t me</button>
          </Match>
        </Switch>
      </div>
    </AuthStage>
  );
}
