import { Show } from 'solid-js';

/**
 * The marks of the sign-in pages, in Pokoin's own look: a round navy frame, a 1.9 gold stroke, round caps. Kept in one
 * place so the phone page and the plain page draw the same person, screen and tick.
 */
const PATHS = {
  person: () => <path d="M12 12a4.2 4.2 0 1 0 0-8.4 4.2 4.2 0 0 0 0 8.4zM4.8 20.2a7.2 7.2 0 0 1 14.4 0" />,
  key: () => <path d="M12.5 15.5a4 4 0 1 0-4-4M8.5 11.5L19 22M16 19l2-2M13 16l2-2" />,
  // The marks of the email form: what a field is for, and what the two buttons and the submit do.
  lock: () => <path d="M6.5 10.5V8a5.5 5.5 0 0 1 11 0v2.5M5 10.5h14a1.5 1.5 0 0 1 1.5 1.5v7a1.5 1.5 0 0 1-1.5 1.5H5a1.5 1.5 0 0 1-1.5-1.5v-7A1.5 1.5 0 0 1 5 10.5zM12 14.5v2.5" />,
  at: () => <><circle cx="12" cy="12" r="4" /><path d="M16 8v5a3 3 0 0 0 6 0v-1a10 10 0 1 0-3.9 7.9" /></>,
  eye: () => <><path d="M2.5 12S6 6 12 6s9.5 6 9.5 6-3.5 6-9.5 6-9.5-6-9.5-6z" /><circle cx="12" cy="12" r="3" /></>,
  eyeOff: () => <path d="M4 4l16 16M12 6c6 0 9.5 6 9.5 6a17.4 17.4 0 0 1-2.6 3.2M6.6 8.4A16.4 16.4 0 0 0 2.5 12s3.5 6 9.5 6c1.2 0 2.3-.2 3.3-.6M9.6 10a3 3 0 0 0 4.3 4.2" />,
  enter: () => <path d="M14 4h4a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-4M9.5 15.5 14 12 9.5 8.5M14 12H3.5" />,
  join: () => <path d="M10 11.5a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM3.5 20.5a6.7 6.7 0 0 1 11.2-5M17.5 14.5v7M14 18h7" />,
  go: () => <path d="M4 12h14.5M13 7l5 5-5 5" />,
  wallet: () => <path d="M3 7a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Zm13 4h4v4h-4a2 2 0 0 1 0-4Z" />,
  device: () => <path d="M7.5 4h9a1.5 1.5 0 0 1 1.5 1.5v13A1.5 1.5 0 0 1 16.5 20h-9A1.5 1.5 0 0 1 6 18.5v-13A1.5 1.5 0 0 1 7.5 4zM10.5 17.5h3" />,
  location: () => <path d="M12 21s7-5.5 7-11a7 7 0 1 0-14 0c0 5.5 7 11 7 11zM12 12.5a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5z" />,
  tick: () => <path d="M4.5 12.5l5 5L20 7" />,
  cross: () => <path d="M6 6l12 12M18 6L6 18" />,
  phoneTick: () => <><rect x="6" y="2" width="12" height="20" rx="3" /><path d="M10.5 18.5h3M9.5 10.5l2 2 3.5-4" /></>,
  again: () => <path d="M20 11a8 8 0 1 0-2.3 6.3M20 5v6h-6" />,
  tab: () => <path d="M4 7a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2zM4 9h16M9 14h6M13 11.8l2.3 2.2-2.3 2.2" />,
  mail: () => <><rect x="2.5" y="5" width="19" height="14" rx="3" /><path d="M3.5 7.5l8.5 6 8.5-6" /></>,
  screen: () => <><rect x="2.5" y="4" width="19" height="12.5" rx="2.5" /><path d="M8.5 20.5h7M12 16.5v4" /></>,
  globe: () => <><circle cx="12" cy="12" r="9.5" /><path d="M2.5 12h19M12 2.5c3 3 3.8 6 3.8 9.5s-.8 6.5-3.8 9.5c-3-3-3.8-6-3.8-9.5s.8-6.5 3.8-9.5z" /></>,
  // A tool that asks is a terminal; what it may do is drawn with the marks of the shop it reads.
  terminal: () => <path d="M3 5h18v14H3zM6.5 10.5l2.5 2-2.5 2M12 15h5" />,
  search: () => <path d="M11 4.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13zM15.8 15.8L20.5 20.5" />,
  cart: () => <path d="M3 4h2.2l2.3 10.4a2 2 0 0 0 2 1.6h8.1a2 2 0 0 0 2-1.5L21 8.5H6M9.5 20h.01M18 20h.01" />,
  sliders: () => <path d="M4 7h9M19 7h1M4 17h3M13 17h7M16 5.2a1.8 1.8 0 1 1 0 3.6 1.8 1.8 0 0 1 0-3.6M10 15.2a1.8 1.8 0 1 1 0 3.6 1.8 1.8 0 0 1 0-3.6" />,
};

/** A name that is not in the list draws nothing, so a missing mark can never stop a page. */
export default function AuthIcon(props) {
  return <svg class="as-i" viewBox="0 0 24 24" aria-hidden="true">{PATHS[props.name]?.() || null}</svg>;
}

/** Google's own mark, in its own colours. */
export function GoogleMark() {
  return (
    <svg viewBox="0 0 48 48" aria-hidden="true">
      <path fill="#4285F4" d="M45 24.5c0-1.6-.1-2.7-.4-4H24v7.5h12c-.2 2-1.6 4.9-4.5 6.9v4.8h6.9C42.5 36 45 30.8 45 24.5z" />
      <path fill="#34A853" d="M24 46c5.9 0 10.9-2 14.5-5.3l-7-5.4c-1.9 1.3-4.3 2.2-7.5 2.2-5.8 0-10.7-3.8-12.4-9.1H4.4v5.5C8 41 15.4 46 24 46z" />
      <path fill="#FBBC05" d="M11.6 28.4c-.5-1.4-.7-2.9-.7-4.4s.3-3 .7-4.4v-5.5H4.4C2.9 17 2 20.4 2 24s.9 7 2.4 9.9z" />
      <path fill="#EA4335" d="M24 10.5c4.1 0 6.9 1.8 8.4 3.3l6.2-6C34.9 4.3 29.9 2 24 2 15.4 2 8 7 4.4 14.1l7.2 5.5C13.3 14.3 18.2 10.5 24 10.5z" />
    </svg>
  );
}

/** True while Google says its button is ready; the page works without it. */
export function GoogleState(props) {
  return (
    <Show when={props.ready()}>
      <div class="ag-gbtn" data-google-button />
    </Show>
  );
}
