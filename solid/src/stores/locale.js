import { createSignal } from 'solid-js';
import {
  getPrintLang,
  getSearchLang,
  subscribePrintLang,
  subscribeSearchLang,
} from '@market/locale.js';
import { game } from '@market/game.js';
import { fromExternalStore } from '../lib/external.js';

/** Card title language (en/it/jp/…), market/src/locale.js. */
export const searchLang = fromExternalStore(subscribeSearchLang, getSearchLang);

const [printTick, bumpPrint] = createSignal(0);
subscribePrintLang(() => bumpPrint((tick) => tick + 1));

/** Print family chip of one game (all/western/japanese/…), market/src/locale.js. */
export function printLangFor(gameId) {
  printTick();
  return getPrintLang(gameId);
}

/**
 * Chip of the game being browsed. An accessor, not a memo: the value changes
 * when the chip changes (the tick) and when the site changes (`game()` is a
 * reactive source), and reading both here keeps every existing `printLang()`
 * call site — including `untrack(printLang)` — working unchanged.
 */
export function printLang() {
  return printLangFor(game()?.id);
}
