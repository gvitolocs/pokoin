/** Line icons of the sign-in pages: one stroke, drawn on 24 units, coloured by the text around them. */
const PATHS = {
  enter: () => <path d="M14 4h4a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-4M4 12h11M11 8l4 4-4 4" />,
  join: () => <><circle cx="10" cy="8" r="4" /><path d="M3 20c0-3.6 3-6 7-6 1.3 0 2.5.3 3.5.7M18 14v6M15 17h6" /></>,
  person: () => <><circle cx="12" cy="8" r="4" /><path d="M4.5 20.5c0-3.8 3.3-6.5 7.5-6.5s7.5 2.7 7.5 6.5" /></>,
  at: () => <><circle cx="12" cy="12" r="4" /><path d="M16 8v5a3 3 0 0 0 6 0v-1a10 10 0 1 0-4 8" /></>,
  lock: () => <><rect x="5" y="11" width="14" height="10" rx="3" /><path d="M8 11V7.5a4 4 0 0 1 8 0V11M12 15v2" /></>,
  eye: () => <><path d="M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12z" /><circle cx="12" cy="12" r="3" /></>,
  eyeOff: () => <><path d="M4 5l16 15M9.5 5.3A10 10 0 0 1 12 5c6.4 0 10 7 10 7a17 17 0 0 1-3 3.8M6 7.5A17 17 0 0 0 2 12s3.6 7 10 7a10 10 0 0 0 4-.8" /></>,
  wallet: () => <><path d="M19 7V5.5A1.5 1.5 0 0 0 17.5 4H5.5a2.5 2.5 0 0 0 0 5H19a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H5.5A2.5 2.5 0 0 1 3 17.5v-11" /><circle cx="16.5" cy="14.5" r="1.3" fill="currentColor" /></>,
  go: () => <path d="M4 12h15M13 6l6 6-6 6" />,
  back: () => <path d="M20 12H5M11 6l-6 6 6 6" />,
  tick: () => <path d="M4.5 12.5l5 5L20 7" />,
  cross: () => <path d="M6 6l12 12M18 6L6 18" />,
  phoneTick: () => <><rect x="6" y="2" width="12" height="20" rx="3" /><path d="M10.5 18.5h3M9.5 10.5l2 2 3.5-4" /></>,
  again: () => <path d="M20 11a8 8 0 1 0-2.3 6.3M20 5v6h-6" />,
  tab: () => <path d="M4 7a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2zM4 9h16M9 14h6M13 11.8l2.3 2.2-2.3 2.2" />,
  mail: () => <><rect x="2.5" y="5" width="19" height="14" rx="3" /><path d="M3.5 7.5l8.5 6 8.5-6" /></>,
  screen: () => <><rect x="2.5" y="4" width="19" height="12.5" rx="2.5" /><path d="M8.5 20.5h7M12 16.5v4" /></>,
  globe: () => <><circle cx="12" cy="12" r="9.5" /><path d="M2.5 12h19M12 2.5c3 3 3.8 6 3.8 9.5s-.8 6.5-3.8 9.5c-3-3-3.8-6-3.8-9.5s.8-6.5 3.8-9.5z" /></>,
};

export default function AuthIcon(props) {
  return <svg class="as-i" viewBox="0 0 24 24" aria-hidden="true">{PATHS[props.name]()}</svg>;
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
