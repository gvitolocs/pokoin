import { children, createEffect, Match, Switch } from 'solid-js';
import { useGameNavigate } from '../../lib/game-navigate.js';
import { authFrom } from '@market/punchouts.js';
import { SessionWait } from '../../components/Desk.jsx';
import { authReady, signedIn } from '../../stores/auth.js';

/**
 * React's `if (!ready) <SessionWait />; if (!signedIn) <Navigate to={authFrom(path)} replace />`
 * guard: children mount only for a signed-in member. `to` overrides the
 * sign-in URL (ScanDesk links /auth?from= directly, without authFrom);
 * `wait` replaces the generic SessionWait skeleton.
 */
export function RequireSignIn(props) {
  const navigate = useGameNavigate();
  createEffect(
    () => authReady() && !signedIn(),
    (out) => {
      if (out) navigate(props.to || authFrom(props.from), { replace: true });
    },
  );
  const wait = children(() => props.wait);
  return (
    <Switch>
      <Match when={!authReady()}>{wait() ?? <SessionWait />}</Match>
      <Match when={signedIn()}>{props.children}</Match>
    </Switch>
  );
}
