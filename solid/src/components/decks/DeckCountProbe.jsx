import { createEffect, onCleanup } from 'solid-js';
import { useDeckStore } from '../../pages/decks/deck-runtime.js';

/**
 * Reports how many decks the person has so the Cards tab can show the count
 * beside "My decks" without mounting the whole panel.
 */
export default function DeckCountProbe(props) {
  const { state, dispose } = useDeckStore(props.preview);
  onCleanup(dispose);
  createEffect(() => state().decks.length, (count) => { props.onCount?.(count); });
  return null;
}
