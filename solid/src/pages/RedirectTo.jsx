import { useLocation, useRouteMatches } from '@solidjs/router';
import { useGameNavigate } from '../lib/game-navigate.js';
import { untrack } from 'solid-js';

/**
 * Declarative redirect for a route whose `info.to` names the target (React
 * `<Navigate replace>`), or works it out from the address it was opened under.
 */
export default function RedirectTo() {
  const navigate = useGameNavigate();
  const matches = useRouteMatches();
  const location = useLocation();
  const to = untrack(() => {
    const target = matches().at(-1)?.route?.info?.to || '/marketplace';
    return typeof target === 'function' ? target(`${location.pathname}${location.search || ''}`) : target;
  });
  navigate(to, { replace: true });
  return null;
}
