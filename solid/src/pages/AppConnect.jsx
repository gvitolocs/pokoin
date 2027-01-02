import { createEffect, createSignal, For, Match, onSettled, Show, Switch } from 'solid-js';
import { isAuthFramed } from '@market/auth-google.js';
import { accessChoices, askedDays, askerName, dayChoices, dropCode, keepCode, lowerAccess, takeCode } from '@market/tool-connect.js';
import { authFrom } from '@market/punchouts.js';
import AuthStage from '../components/auth/AuthStage.jsx';
import { Dots, Facts, Framed, Numbers, Said, askFailure, askSend, takeHashCode } from '../components/auth/ask.jsx';
import AuthIcon from '../components/auth/icons.jsx';
import { noindexPage } from '../components/auth/noindex.js';
import { connectPreview } from './tool-preview.js';
import { authConfirmed, authUid, authUser, loadAuth } from '../stores/auth.js';

const SAID = {
  approved: { icon: 'terminal', title: 'Connected', text: 'Go back to your terminal.' },
  refused: { icon: 'cross', title: 'That was not the number', text: 'Tap the number your terminal shows.' },
  blocked: { icon: 'lock', title: 'You said no', text: 'Your terminal was told. Nothing was connected.' },
  expired: { icon: 'again', title: 'This code has run out', text: 'Run pokoin login again and use the new link.' },
  busy: { icon: 'again', title: 'Too many tries', text: 'Wait ten minutes, then use the link again.' },
  failed: { icon: 'again', title: 'Pokoin could not be reached', text: 'Check your connection, then reload this page.' },
  empty: { icon: 'terminal', title: 'Nothing is asking', text: 'Run pokoin login and follow the link it prints.' },
  out: { icon: 'person', title: 'Not signed in here', text: 'Sign in on this computer first, then open the link again.' },
};

const WHAT = { read: 'Look only', sell: 'Look and sell' };
const CAPS = [
  { icon: 'search', words: 'Search and prices', needs: 'read' },
  { icon: 'cart', words: 'Your shop and sales', needs: 'read' },
  { icon: 'sliders', words: 'Change prices and stock', needs: 'sell' },
];

/**
 * /app/connect, where the link a tool printed leads: the person decides whether that program on their own computer may
 * reach their account, how far and for how long. The code comes in the address fragment and never in a request log; it is
 * kept for one round trip to `/auth` and for five minutes.
 */
export default function AppConnect() {
  const preview = import.meta.env.DEV ? connectPreview(window.location.search) : null;
  const framed = isAuthFramed();
  const code = preview ? '' : takeHashCode() || takeCode(window.sessionStorage);
  const [asked, setAsked] = createSignal(preview?.asked || null);
  const [end, setEnd] = createSignal(preview ? preview.end : (code ? '' : 'empty'));
  const [busy, setBusy] = createSignal(false);
  const [may, setMay] = createSignal('read');
  const [forDays, setForDays] = createSignal(90);
  document.title = 'Allow this tool · Pokoin';

  onSettled(() => {
    loadAuth().catch(() => setEnd('failed'));
    return noindexPage();
  });

  const send = (step, body) => askSend(`/api/tool-sign-in/${step}`, code, body);

  createEffect(
    () => (framed || !code || !authConfirmed() ? '' : authUid() || 'out'),
    (who) => {
      if (!who || asked() || end()) return;
      if (who === 'out') {
        setEnd('out');
        return;
      }
      send('look', {}).then((say) => {
        setAsked(say);
        setMay(lowerAccess(say.access, say.access));
        setForDays(askedDays(say.days));
      }, (err) => setEnd(askFailure(err)));
    },
  );

  // The code runs out on the terminal's clock, so the page counts down to the same moment.
  createEffect(
    () => (end() ? 0 : Number(asked()?.expiresInMs) || 0),
    (left) => {
      if (!left) return;
      const stop = setTimeout(() => setEnd('expired'), left);
      return () => clearTimeout(stop);
    },
  );

  async function answer(body) {
    if (busy() || end()) return;
    setBusy(true);
    try {
      if (preview) setEnd(body.refuse ? 'blocked' : 'approved');
      else {
        const { state } = await send('answer', {
          ...body,
          ...(body.refuse ? {} : { access: lowerAccess(asked().access, may()), days: forDays() }),
        });
        setEnd(state === 'approved' ? 'approved' : 'refused');
      }
      dropCode(window.sessionStorage);
    } catch (err) {
      setEnd(askFailure(err));
    } finally {
      setBusy(false);
    }
  }

  const me = () => authUser()?.displayName || authUser()?.email || 'your account';
  const choices = () => accessChoices(asked()?.access);
  const caps = () => CAPS.filter((cap) => cap.needs === 'read' || may() === 'sell');

  return (
    <AuthStage>
      <div class="as-form as-ask">
        <Switch>
          <Match when={framed}>
            <Framed href="/app/connect" />
          </Match>
          <Match when={end()}>
            <Said
              state={end()}
              icon={SAID[end()].icon}
              mark={end() === 'approved'}
              title={SAID[end()].title}
              text={SAID[end()].text}
            />
            <Show when={end() === 'out'}>
              <a class="as-go as-wide" href={authFrom('/app/connect')} onClick={() => keepCode(window.sessionStorage, code)}>Sign in</a>
            </Show>
          </Match>
          <Match when={!asked()}>
            <Dots />
          </Match>
          <Match when={true}>
            <h1>Let this tool reach Pokoin?</h1>
            <Facts
              me={me()}
              toolIcon="terminal"
              tool={askerName(asked())}
              country={asked().country}
              sameCountry={asked().sameCountry}
            />
            <Show when={asked().sameCountry === false}>
              <p class="as-warn" role="alert">This request comes from another country.</p>
            </Show>
            <div class={['as-seg', 'as-may', { 'is-one': choices().length === 1, 'is-up': may() === 'sell' }]} role="group" aria-label="What it may do">
              <u />
              <For each={choices()}>
                {(kind) => <button type="button" aria-pressed={may() === kind ? 'true' : 'false'} onClick={() => setMay(kind)}>{WHAT[kind]}</button>}
              </For>
            </div>
            <ul class="as-caps">
              <For each={caps()}>
                {(cap) => <li><AuthIcon name={cap.icon} /><span>{cap.words}</span></li>}
              </For>
            </ul>
            <p class="as-never"><AuthIcon name="lock" />It can never spend money or move PKN.</p>
            <div class="as-days" role="group" aria-label="How long it stays allowed">
              <For each={dayChoices(asked().days)}>
                {(days) => <button type="button" aria-pressed={forDays() === days ? 'true' : 'false'} onClick={() => setForDays(days)}><b>{days}</b><span>days</span></button>}
              </For>
            </div>
            <p>Tap the number your terminal shows.</p>
            <Numbers numbers={asked().numbers || []} busy={busy()} label="The number your terminal shows" onPick={(number) => answer({ number })} />
            <p class="as-small">Only say yes if you started this in your own terminal.</p>
            <button class="as-no" type="button" disabled={busy()} onClick={() => answer({ refuse: true })}>It wasn’t me</button>
          </Match>
        </Switch>
      </div>
    </AuthStage>
  );
}
