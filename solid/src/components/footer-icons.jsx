/**
 * The four marks the footer needs and the pricer set has not: a lock for Trade
 * Safe, the two profiles, and the chevron of a folded group. Same drawing rules as
 * `pricer/icons.jsx` — a 24 grid, a 1.8 stroke, round ends.
 */

function Icon(props) {
  return (
    <svg
      class={['foot-icon', props.class]}
      viewBox="0 0 24 24"
      width={props.size || 20}
      height={props.size || 20}
      fill="none"
      stroke="currentColor"
      stroke-width="1.8"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      {props.children}
    </svg>
  );
}

export function LockIcon(props) {
  return (
    <Icon {...props}>
      <rect x="4.5" y="10.5" width="15" height="9.5" rx="2.2" />
      <path d="M8 10.5V8a4 4 0 0 1 8 0v2.5M12 14.5v2" />
    </Icon>
  );
}

export function YouTubeIcon(props) {
  return (
    <Icon {...props}>
      <rect x="3" y="6.5" width="18" height="11" rx="3.5" />
      <path d="M10.5 9.8v4.4l3.8-2.2z" />
    </Icon>
  );
}

export function XIcon(props) {
  return (
    <Icon {...props}>
      <path d="m5.5 5.5 13 13M18.5 5.5l-13 13" />
    </Icon>
  );
}

/** Points down; CSS turns it up on an open group. */
export function ChevronIcon(props) {
  return (
    <Icon {...props}>
      <path d="M6.5 9.5 12 15l5.5-5.5" />
    </Icon>
  );
}
