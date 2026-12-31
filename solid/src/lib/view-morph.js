import { flush } from 'solid-js';
import { morphView } from '@market/view-morph.js';

/**
 * Solid binding around `morphView`: attach `ref` to the wrapper around the
 * cards, and run view switches through `turn(() => setView(...))` so the new
 * DOM has painted before the glide is measured.
 */
export function createViewMorph() {
  let root = null;

  function ref(node) {
    root = node || null;
  }

  function turn(change) {
    morphView(root, () => {
      change?.();
      flush();
    });
  }

  return { ref, turn };
}

export default createViewMorph;
