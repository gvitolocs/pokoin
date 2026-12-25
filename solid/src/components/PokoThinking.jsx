import { createEffect, createSignal, For, Show } from 'solid-js';
import { POKO_FULL_NAME } from '@market/poko-chat.js';

/**
 * Poko AI working indicator — SolidJS port of affectUI's ThinkingLoader
 * (flohoeller/affectui, MIT), themed for Pokoin's Night Space gold palette.
 * Renders an 8-ray rotating spinner alongside rolling, shimmering phase labels
 * that smoothly glide to fit each incoming phase's width.
 */
const DEFAULT_PHASES = [
  'Thinking',
  'Checking cards & prices',
  'Writing reply',
];

const RAYS = [0, 1, 2, 3, 4, 5, 6, 7];

export default function PokoThinking(props) {
  const phases = () => {
    const given = Array.isArray(props.phases) ? props.phases.filter(Boolean) : [];
    return given.length ? given : DEFAULT_PHASES;
  };
  const intervalMs = () => {
    const ms = Number(props.interval);
    return Number.isFinite(ms) && ms >= 400 ? ms : 2200;
  };

  const [step, setStep] = createSignal(0);
  const [shown, setShown] = createSignal({ key: 0, text: phases()[0] });
  const [leaving, setLeaving] = createSignal(null);

  let boxEl;
  let currentEl;
  let measured = false;

  createEffect(() => [phases().length, intervalMs()], ([count, ms]) => {
    setStep(0);
    if (count < 2) return undefined;
    const id = window.setInterval(() => {
      setStep((s) => (s + 1 < count ? s + 1 : count - 1));
    }, ms);
    return () => window.clearInterval(id);
  });

  const activeText = () => {
    const list = phases();
    const idx = Math.min(Math.max(step(), 0), list.length - 1);
    return list[idx] || DEFAULT_PHASES[0];
  };

  createEffect(activeText, (nextText) => {
    const prev = shown();
    if (nextText === prev.text) return;
    setLeaving(prev);
    setShown({ key: prev.key + 1, text: nextText });
  });

  function fitWidth() {
    if (!boxEl || !currentEl) return;
    const width = Math.ceil(currentEl.scrollWidth) + 2;
    if (!measured) {
      boxEl.style.transition = 'none';
      boxEl.style.width = `${width}px`;
      void boxEl.offsetWidth;
      boxEl.style.transition = '';
      measured = true;
    } else {
      boxEl.style.width = `${width}px`;
    }
  }

  createEffect(() => shown().key, () => {
    queueMicrotask(fitWidth);
  });

  return (
    <span
      class={['ui-tl', props.class].filter(Boolean).join(' ')}
      data-size={props.size || 'md'}
      data-variant={props.variant || 'pill'}
      role="status"
      aria-live="polite"
      aria-label={`${POKO_FULL_NAME} is ${activeText().toLowerCase()}`}
    >
      <span class="ui-tl__icon" aria-hidden="true">
        <svg class="ui-tl__spinner" viewBox="0 0 16 16">
          <For each={RAYS}>
            {(i) => (
              <line
                x1="8"
                y1="1.75"
                x2="8"
                y2="4.75"
                transform={`rotate(${i * 45} 8 8)`}
                style={{ 'animation-delay': `${(i - 8) * 100}ms` }}
              />
            )}
          </For>
        </svg>
      </span>
      <span class="ui-tl__text" ref={(el) => { boxEl = el; }}>
        <Show when={leaving()}>
          {(old) => (
            <span
              class="ui-tl__label ui-tl__label--out"
              aria-hidden="true"
              onAnimationEnd={() => setLeaving(null)}
            >
              {old().text}
            </span>
          )}
        </Show>
        <span
          ref={(el) => { currentEl = el; }}
          class={['ui-tl__label ui-tl__shine', { 'ui-tl__label--in': shown().key > 0 }]}
          data-text={shown().text}
        >
          {shown().text}
        </span>
      </span>
    </span>
  );
}
