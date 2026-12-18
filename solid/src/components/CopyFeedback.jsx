import { Show } from 'solid-js';

/**
 * Animated clipboard -> stroke-drawn checkmark + vertical slot-swap label,
 * adapted from guanmo-ai/ui-moments (MIT) Copy Button.
 */
export function CopyMorphIcon(props) {
  const size = () => props.size || 15;
  return (
    <span class="ui-copy-icon" data-done={props.copied ? '' : undefined} aria-hidden="true">
      <svg class="ui-copy-clip" viewBox="0 0 24 24" width={size()} height={size()} fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <rect x="9" y="9" width="13" height="13" rx="2" />
        <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
      </svg>
      <svg class="ui-copy-check" viewBox="0 0 24 24" width={size()} height={size()} fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round">
        <path d="M5 13l4.5 4.5L19 7" pathLength="1" />
      </svg>
    </span>
  );
}

export default function CopyFeedback(props) {
  return (
    <span class="ui-copy-body" data-done={props.copied ? '' : undefined}>
      <CopyMorphIcon copied={props.copied} size={props.iconSize || 15} />
      <Show when={props.label}>
        <span class="ui-copy-swap">
          <span class="ui-copy-slot">{props.label}</span>
          <span class="ui-copy-slot">{props.doneLabel || 'Copied'}</span>
        </span>
      </Show>
    </span>
  );
}
