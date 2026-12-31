import { For, Show } from 'solid-js';
import { CheckIcon } from './zero-icons.jsx';

/** The boxes with what is left in them: a column beside the cards, a row of chips on a phone. */
export default function BoxNav(props) {
  return (
    <nav class="zb-nav" aria-label="Boxes">
      <For each={props.boxes} keyed={(box) => box.key}>
        {(box, index) => (
          <>
            <Show when={index() > 0 && box().game !== props.boxes[index() - 1]?.game}><span class="zb-nav-gap" /></Show>
            <button type="button" class={['zb-nav-box', { 'is-done': box().done }]} data-game={box().game} title={box().gameLabel || undefined} onClick={() => props.onGo(box().key)}>
              {props.mark({ game: box().game })}
              <span class="zb-nav-name">{box().short}</span>
              <Show when={!box().done} fallback={<CheckIcon size={18} />}>
                <span class="zb-nav-open" aria-label={`${box().open} to pick`}>{box().open}</span>
              </Show>
            </button>
          </>
        )}
      </For>
    </nav>
  );
}
