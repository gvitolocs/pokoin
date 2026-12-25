import { Match, Switch } from 'solid-js';

/**
 * The pricer's icons: inline stroke SVGs that take the text colour. Always
 * decorative (`aria-hidden`); the label next to them says what they mean.
 */
function Icon(props) {
  return (
    <svg
      class={['pricer-icon', props.class]}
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

/** A price tag: the pricer itself. */
export function TagIcon(props) {
  return (
    <Icon {...props}>
      <path d="M3.5 12.5 11 5h7.5v7.5L11 20z" />
      <circle cx="15" cy="8.5" r="1.2" />
    </Icon>
  );
}

/** Match the market: "=" in a circle. */
export function MatchIcon(props) {
  return (
    <Icon {...props}>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M8.5 10h7M8.5 14h7" />
    </Icon>
  );
}

/** Undercut: an arrow down. */
export function UndercutIcon(props) {
  return (
    <Icon {...props}>
      <path d="M12 4.5v15M6 13.5l6 6 6-6" />
    </Icon>
  );
}

/** Sit above the market: an arrow up. */
export function PremiumIcon(props) {
  return (
    <Icon {...props}>
      <path d="M12 19.5v-15M6 10.5l6-6 6 6" />
    </Icon>
  );
}

/** Sold median (last 30 days): a calendar. */
export function CalendarIcon(props) {
  return (
    <Icon {...props}>
      <rect x="4" y="5.5" width="16" height="14" rx="2" />
      <path d="M4 10h16M8.5 3.5v4M15.5 3.5v4" />
    </Icon>
  );
}

/** A pricing group: stacked cards. */
export function GroupIcon(props) {
  return (
    <Icon {...props}>
      <rect x="7" y="7" width="12" height="13" rx="2" />
      <path d="M5 16.5V6a2 2 0 0 1 2-2h8.5" />
    </Icon>
  );
}

export function PlusIcon(props) {
  return (
    <Icon {...props}>
      <path d="M12 5v14M5 12h14" />
    </Icon>
  );
}

/** "Batch default": a box (the batch's own choice). */
export function BatchIcon(props) {
  return (
    <Icon {...props}>
      <path d="M4 8.5 12 4l8 4.5v7L12 20l-8-4.5z" />
      <path d="M4 8.5 12 13l8-4.5M12 13v7" />
    </Icon>
  );
}

/** "No pricing": a slashed circle. */
export function NoneIcon(props) {
  return (
    <Icon {...props}>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M6 18 18 6" />
    </Icon>
  );
}

export function CloseIcon(props) {
  return (
    <Icon {...props}>
      <path d="M6 6l12 12M18 6 6 18" />
    </Icon>
  );
}

export function BackIcon(props) {
  return (
    <Icon {...props}>
      <path d="M14.5 6 8.5 12l6 6" />
    </Icon>
  );
}

/** The action icon of a strategy tile (`strategyTile(...).icon`). */
export function ActionIcon(props) {
  return (
    <Switch fallback={<MatchIcon size={props.size} />}>
      <Match when={props.action === 'undercut'}><UndercutIcon size={props.size} /></Match>
      <Match when={props.action === 'premium'}><PremiumIcon size={props.size} /></Match>
    </Switch>
  );
}

export function BoltIcon(props) {
  return (
    <Icon {...props}>
      <path d="M13 2.5 5 13h6l-1 8.5L19 11h-6l0-8.5Z" />
    </Icon>
  );
}

export function TrendIcon(props) {
  return (
    <Icon {...props}>
      <path d="M3.5 16.5 9 11l4 3.5 7.5-8" />
      <path d="M15.5 6.5h5v5" />
    </Icon>
  );
}

/** A note on how the numbers were measured: "i" in a circle. */
export function InfoCircleIcon(props) {
  return (
    <Icon {...props}>
      <circle cx="12" cy="12" r="9" />
      <path d="M12 11v6M12 7.5v.5" />
    </Icon>
  );
}

export function ShieldIcon(props) {
  return (
    <Icon {...props}>
      <path d="M12 3.5 5 6.5v5.2c0 4.5 3 7.6 7 8.8 4-1.2 7-4.3 7-8.8V6.5l-7-3Z" />
    </Icon>
  );
}

export function CrownIcon(props) {
  return (
    <Icon {...props}>
      <path d="M3.5 17.5h17l-1.3-9-4.2 3.5L12 6l-3 6-4.2-3.5-1.3 9Z" />
    </Icon>
  );
}

export function FlameIcon(props) {
  return (
    <Icon {...props}>
      <path d="M12 3.5c2.2 2.8 5.5 5 5.5 9.2a5.5 5.5 0 0 1-11 0c0-2.1 1-3.8 2.2-5.1.2 1.5 1 2.4 2.1 2.6-.4-2.4.1-4.8 1.2-6.7Z" />
    </Icon>
  );
}

export function SparkleIcon(props) {
  return (
    <Icon {...props}>
      <path d="M12 3.5 14.1 9.9 20.5 12l-6.4 2.1L12 20.5l-2.1-6.4L3.5 12l6.4-2.1L12 3.5Z" />
    </Icon>
  );
}

/** Custom strategy icon (falls back to ActionIcon when icon is empty/'auto'). */
export function StrategyIcon(props) {
  return (
    <Switch fallback={<ActionIcon action={props.action} size={props.size} class={props.class} />}>
      <Match when={props.icon === 'bolt'}><BoltIcon size={props.size} class={props.class} /></Match>
      <Match when={props.icon === 'tag'}><TagIcon size={props.size} class={props.class} /></Match>
      <Match when={props.icon === 'trend'}><TrendIcon size={props.size} class={props.class} /></Match>
      <Match when={props.icon === 'shield'}><ShieldIcon size={props.size} class={props.class} /></Match>
      <Match when={props.icon === 'crown'}><CrownIcon size={props.size} class={props.class} /></Match>
      <Match when={props.icon === 'flame'}><FlameIcon size={props.size} class={props.class} /></Match>
      <Match when={props.icon === 'sparkle'}><SparkleIcon size={props.size} class={props.class} /></Match>
    </Switch>
  );
}

/** Bulk "Condition": a card with a grade tick. */
export function ConditionIcon(props) {
  return (
    <Icon {...props}>
      <rect x="5" y="3.5" width="14" height="17" rx="2.5" />
      <path d="M8.8 12.4 11 14.6l4.2-4.6" />
    </Icon>
  );
}

/** Bulk "Language": a globe. */
export function LanguageIcon(props) {
  return (
    <Icon {...props}>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M3.5 12h17" />
      <path d="M12 3.5c2.3 2.5 2.3 14.5 0 17M12 3.5c-2.3 2.5-2.3 14.5 0 17" />
    </Icon>
  );
}

/** Bulk "Qty": a hash (how many copies). */
export function QuantityIcon(props) {
  return (
    <Icon {...props}>
      <path d="M9.5 4 8 20M16 4l-1.5 16M4.5 9h15M4 15h15" />
    </Icon>
  );
}

/** Bulk "Location": a labelled storage box. */
export function LocationIcon(props) {
  return (
    <Icon {...props}>
      <rect x="3.5" y="7" width="17" height="12.5" rx="2" />
      <path d="M3.5 11.5h17M9.5 7V4h5v3" />
    </Icon>
  );
}

/** Bulk "Flags": a flag on a pole. */
export function FlagIcon(props) {
  return (
    <Icon {...props}>
      <path d="M6.5 20.5V4" />
      <path d="M6.5 5h10.5l-2.2 4 2.2 4H6.5z" />
    </Icon>
  );
}

/** Bulk "Status": a power mark (live / paused). */
export function StatusIcon(props) {
  return (
    <Icon {...props}>
      <path d="M12 3.5v8" />
      <path d="M7 6.6a7.6 7.6 0 1 0 10 0" />
    </Icon>
  );
}

/** "Only cards that are" narrowing: a funnel. */
export function FilterIcon(props) {
  return (
    <Icon {...props}>
      <path d="M4 5.5h16l-6.2 7v6.2L10.2 20v-7.5z" />
    </Icon>
  );
}

/** The row preview's old → new step: an arrow right. */
export function ArrowRightIcon(props) {
  return (
    <Icon {...props}>
      <path d="M4.5 12h13.5" />
      <path d="M13 6.8 18.2 12 13 17.2" />
    </Icon>
  );
}

/** A one-way CardTrader link: an arrow stopped by a wall. */
export function OneWayIcon(props) {
  return (
    <Icon {...props}>
      <path d="M3.5 12h12" />
      <path d="M11.5 7 16.5 12l-5 5" />
      <path d="M20 5.5v13" />
    </Icon>
  );
}
