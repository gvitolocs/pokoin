/**
 * The desk's scan tabs: which tab is active, how a reload finds it again, and
 * the generation guard that keeps an answer from a tab the seller left out of
 * the tab they are on now. Pure — the storage goes in and out as a parameter.
 */

export const ACTIVE_TAB_KEY_PREFIX = 'pokoin.scan.active-tab';

/** One key per seller: a shared account in two browsers keeps its own tab. */
export function activeTabKey(uid) {
  return `${ACTIVE_TAB_KEY_PREFIX}:${String(uid || '')}`;
}

export function readActiveTabId(store, uid) {
  try {
    return String(store?.getItem(activeTabKey(uid)) || '');
  } catch (_) {
    return '';
  }
}

export function writeActiveTabId(store, uid, batchId) {
  try {
    if (batchId) store?.setItem(activeTabKey(uid), String(batchId));
    else store?.removeItem(activeTabKey(uid));
  } catch (_) {
    // private mode: the tab is restored from the open-tab list instead
  }
}

/** The tab a reload lands on: the one the seller left, if it is still open. */
export function pickRestoredTab(tabs, savedId) {
  const list = Array.isArray(tabs) ? tabs : [];
  const id = String(savedId || '');
  if (!id) return '';
  return list.some((tab) => tab?.id === id) ? id : '';
}

/**
 * `Tab N` for the next free number. The count is the floor and the highest
 * number already in use the ceiling, so renaming a tab away from `Tab 1` does
 * not hand the next one out a second `Tab 1`.
 */
export function nextTabLabel(tabs) {
  const list = Array.isArray(tabs) ? tabs : [];
  let highest = list.length;
  for (const tab of list) {
    const match = /^Tab (\d+)$/.exec(String(tab?.title || '').trim());
    if (match) highest = Math.max(highest, Number(match[1]));
  }
  return `Tab ${highest + 1}`;
}

/** One tab's badge: the queue on screen while it is the tab being worked on. */
export function tabCardCount(tab, { current = false, cards = 0 } = {}) {
  if (current) return Number(cards) || 0;
  return Number(tab?.cardCount ?? 0) || 0;
}

/**
 * A monotonically increasing tab generation. Every tab change takes a new
 * number and every answer carries the number it was asked for, so one that is
 * no longer current is dropped: a slow Tab 1 reply can never paint over Tab 2.
 */
export function createTabGeneration() {
  let generation = 0;
  return {
    next() {
      generation += 1;
      return generation;
    },
    get current() {
      return generation;
    },
    isCurrent(asked) {
      return asked === generation;
    },
  };
}