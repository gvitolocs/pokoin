// Cards glide between a grid and a list/table view.
// Framework-free: `morphView(root, change)` measures the pictures marked with
// `data-morph`, runs the view switch, then FLIP-animates the new layout.
// Nothing is allocated or observed until someone switches.

export const MORPH_MS = 460;
export const MORPH_STAGGER_MS = 14;
export const MORPH_MAX_DELAY_MS = 160;
export const MORPH_EASING = 'cubic-bezier(0.2, 0.9, 0.25, 1)';
export const MORPH_ENTER_MS = 260;
export const MORPH_TEXT_DELAY_MS = 140;
export const MORPH_TEXT_MS = 180;
export const MORPH_VISIBLE_MARGIN = 200;
export const MORPH_MAX_ITEMS = 60;
export const MORPH_MOVE_EPSILON = 0.5;

/** Delay for the nth moving card: 14ms after the previous one, capped at 160ms. */
export function morphDelay(index) {
  const n = Number(index);
  if (!Number.isFinite(n) || n <= 0) return 0;
  return Math.min(Math.floor(n) * MORPH_STAGGER_MS, MORPH_MAX_DELAY_MS);
}

/** Whether a rect's box touches the viewport expanded by `margin` on every side. */
export function touchesViewport(rect, width, height, margin = MORPH_VISIBLE_MARGIN) {
  if (!rect) return false;
  const top = Number(rect.top);
  const bottom = Number(rect.bottom);
  const left = Number(rect.left);
  const right = Number(rect.right);
  if (![top, bottom, left, right].every(Number.isFinite)) return false;
  const w = Number.isFinite(Number(width)) ? Number(width) : 0;
  const h = Number.isFinite(Number(height)) ? Number(height) : 0;
  const m = Number.isFinite(Number(margin)) ? Math.max(0, Number(margin)) : MORPH_VISIBLE_MARGIN;
  return bottom >= -m && top <= h + m && right >= -m && left <= w + m;
}

function round(value) {
  const rounded = Math.round(value * 100) / 100;
  return Object.is(rounded, -0) ? 0 : rounded;
}

/** True when two rects differ enough that the card moved or changed size on screen. */
export function rectMoved(fromRect, toRect) {
  if (!fromRect || !toRect) return false;
  const dx = Number(fromRect.left) - Number(toRect.left);
  const dy = Number(fromRect.top) - Number(toRect.top);
  return Number.isFinite(dx) && Number.isFinite(dy)
    && (Math.abs(dx) >= MORPH_MOVE_EPSILON || Math.abs(dy) >= MORPH_MOVE_EPSILON
      || Math.abs((Number(fromRect.width) || 0) - (Number(toRect.width) || 0)) >= 1);
}

/** Transform that draws the picture at `toRect` where and as large as it was at `fromRect`. */
export function morphTransform(fromRect, toRect) {
  const dx = round((Number(fromRect?.left) || 0) - (Number(toRect?.left) || 0));
  const dy = round((Number(fromRect?.top) || 0) - (Number(toRect?.top) || 0));
  const from = Number(fromRect?.width) || 0;
  const to = Number(toRect?.width) || 0;
  const scale = from > 0 && to > 0 ? Math.round((from / to) * 1000) / 1000 : 1;
  return `translate(${dx}px, ${dy}px) scale(${scale})`;
}

function toMap(value) {
  if (value instanceof Map) return value;
  if (!value || typeof value !== 'object') return new Map();
  return new Map(Object.entries(value));
}

/** Keys present before and after whose card moved on screen. */
export function movingKeys(before, after) {
  const prev = toMap(before);
  const next = toMap(after);
  const keys = [];
  for (const [key, from] of prev) {
    const to = next.get(key);
    if (!to) continue;
    if (rectMoved(from, to)) keys.push(key);
  }
  return keys;
}

/** Keys that appear for the first time after the switch. */
export function enteringKeys(before, after) {
  const prev = toMap(before);
  const next = toMap(after);
  const keys = [];
  for (const key of next.keys()) {
    if (!prev.has(key)) keys.push(key);
  }
  return keys;
}

let activeRecords = new Set();

function reducedMotion(options) {
  if (options && options.reducedMotion === true) return true;
  try {
    return typeof window !== 'undefined'
      && typeof window.matchMedia === 'function'
      && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  } catch {
    return false;
  }
}

function canAnimate() {
  try {
    if (typeof Element === 'undefined') return false;
    if (typeof Element.prototype?.animate === 'function') return true;
    return typeof Element.animate === 'function';
  } catch {
    return false;
  }
}

function stopActive() {
  const records = [...activeRecords];
  activeRecords = new Set();
  for (const record of records) {
    try {
      record.stop();
    } catch {
      // ignore cleanup failures
    }
  }
}

function readRect(node) {
  try {
    const rect = node?.getBoundingClientRect?.();
    if (!rect) return null;
    const left = Number(rect.left);
    const top = Number(rect.top);
    const right = Number(rect.right);
    const bottom = Number(rect.bottom);
    if (![left, top, right, bottom].every(Number.isFinite)) return null;
    return {
      left,
      top,
      right,
      bottom,
      width: Number.isFinite(Number(rect.width)) ? Number(rect.width) : right - left,
      height: Number.isFinite(Number(rect.height)) ? Number(rect.height) : bottom - top,
    };
  } catch {
    return null;
  }
}

function viewportSize() {
  try {
    const doc = typeof document !== 'undefined' ? document.documentElement : null;
    const width = Number(typeof window !== 'undefined' ? window.innerWidth : 0)
      || Number(doc?.clientWidth)
      || 0;
    const height = Number(typeof window !== 'undefined' ? window.innerHeight : 0)
      || Number(doc?.clientHeight)
      || 0;
    return { width, height };
  } catch {
    return { width: 0, height: 0 };
  }
}

function findScrollParent(node) {
  try {
    let el = node;
    while (el && el.nodeType === 1) {
      const style = typeof getComputedStyle === 'function' ? getComputedStyle(el) : null;
      const overflowY = style?.overflowY || '';
      const scrollable = /(auto|scroll|overlay)/.test(overflowY)
        && (el.scrollHeight || 0) > (el.clientHeight || 0);
      if (scrollable) {
        const tag = String(el.tagName || '').toLowerCase();
        if (tag !== 'html' && tag !== 'body') return el;
        break;
      }
      el = el.parentElement;
    }
  } catch {
    // fall through to the window
  }
  return null;
}

function adjustScroll(node, delta) {
  if (!delta) return;
  const container = findScrollParent(node);
  if (container) {
    container.scrollTop = (Number(container.scrollTop) || 0) + delta;
    return;
  }
  try {
    if (typeof window === 'undefined') return;
    if (typeof window.scrollBy === 'function') {
      window.scrollBy(0, delta);
    } else if (typeof window.scrollTo === 'function') {
      window.scrollTo(Number(window.scrollX) || 0, (Number(window.scrollY) || 0) + delta);
    }
  } catch {
    // ignore scroll failures
  }
}

function saveStyle(node) {
  try {
    const style = node?.style;
    if (!style || typeof style.setProperty !== 'function') return () => {};
    const prevValue = style.getPropertyValue('transform-origin');
    const prevPriority = typeof style.getPropertyPriority === 'function'
      ? style.getPropertyPriority('transform-origin')
      : '';
    style.setProperty('transform-origin', 'top left', '');
    return () => {
      try {
        if (prevValue) style.setProperty('transform-origin', prevValue, prevPriority);
        else style.removeProperty('transform-origin');
      } catch {
        // ignore style restore failures
      }
    };
  } catch {
    return () => {};
  }
}

/**
 * While its picture flies, a card lets it out of its frame (`data-morphing`
 * opens the frames in between and lifts the picture, see styles.css).
 */
function openFrame(node) {
  let card = null;
  try {
    card = node.closest?.('[data-morph-card]') || null;
    card?.setAttribute?.('data-morphing', '');
  } catch {
    card = null;
  }
  return () => {
    try {
      card?.removeAttribute?.('data-morphing');
    } catch {
      // ignore attribute failures
    }
  };
}

function animateNode(node, keyframes, options, { flies = false } = {}) {
  try {
    if (!node || typeof node.animate !== 'function') return null;
    const restoreStyle = saveStyle(node);
    const closeFrame = flies ? openFrame(node) : () => {};
    const restore = () => {
      restoreStyle();
      closeFrame();
    };
    const animation = node.animate(keyframes, options);
    if (!animation) {
      restore();
      return null;
    }
    const record = {
      stopped: false,
      stop() {
        if (record.stopped) return;
        record.stopped = true;
        try {
          animation.cancel();
        } catch {
          // ignore cancel failures
        }
        restore();
      },
      settle() {
        if (record.stopped) return;
        record.stopped = true;
        restore();
        activeRecords.delete(record);
      },
    };
    activeRecords.add(record);
    try {
      animation.onfinish = () => record.settle();
      animation.oncancel = () => record.settle();
    } catch {
      // ignore handler failures
    }
    return record;
  } catch {
    return null;
  }
}

/**
 * Switch view and glide the marked pictures from their old screen place to
 * their new one. Every failure is contained: the page simply keeps the new
 * layout with no transform left behind.
 */
export function morphView(root, change, options = {}) {
  const run = typeof change === 'function' ? change : () => {};
  let changed = false;
  const applyChange = () => {
    if (changed) return;
    changed = true;
    run();
  };

  try {
    if (reducedMotion(options) || !canAnimate() || !root || root.childElementCount === 0) {
      applyChange();
      return;
    }

    const viewport = viewportSize();
    const firstNodes = root.querySelectorAll('[data-morph]');
    const prev = new Map();
    for (const node of firstNodes) {
      if (prev.size >= MORPH_MAX_ITEMS) break;
      let key = '';
      try {
        key = String(node.getAttribute('data-morph') || '');
      } catch {
        key = '';
      }
      if (!key || prev.has(key)) continue;
      const rect = readRect(node);
      if (!rect || !touchesViewport(rect, viewport.width, viewport.height)) continue;
      prev.set(key, rect);
    }

    // All old positions are read. Stop any in-flight movement only now, so a
    // second switch starts from where the cards are currently drawn.
    stopActive();
    applyChange();

    const nextNodes = root.querySelectorAll('[data-morph]');

    // Keep the reading place: the first measured card still on the page stays
    // at the same screen height while the view changes shape around it.
    let anchorKey = '';
    let anchorNode = null;
    for (const key of prev.keys()) {
      for (const node of nextNodes) {
        try {
          if (node.getAttribute('data-morph') === key) {
            anchorKey = key;
            anchorNode = node;
            break;
          }
        } catch {
          // ignore node attribute failures
        }
      }
      if (anchorNode) break;
    }
    if (anchorNode) {
      const rect = readRect(anchorNode);
      if (rect) {
        const delta = rect.top - prev.get(anchorKey).top;
        if (Math.abs(delta) >= MORPH_MOVE_EPSILON) adjustScroll(anchorNode, delta);
      }
    }

    const nextViewport = viewportSize();
    const next = new Map();
    const nextEls = new Map();
    for (const node of nextNodes) {
      if (next.size >= MORPH_MAX_ITEMS) break;
      let key = '';
      try {
        key = String(node.getAttribute('data-morph') || '');
      } catch {
        key = '';
      }
      if (!key || next.has(key)) continue;
      const rect = readRect(node);
      if (!rect || !touchesViewport(rect, nextViewport.width, nextViewport.height)) continue;
      next.set(key, rect);
      nextEls.set(key, node);
    }

    // All new positions are read. Only now start writing animations.
    let index = 0;
    for (const [key, rect] of next) {
      const node = nextEls.get(key);
      const before = prev.get(key);
      if (before) {
        if (!rectMoved(before, rect)) continue;
        const delay = morphDelay(index++);
        animateNode(
          node,
          [
            { transform: morphTransform(before, rect) },
            { transform: 'translate(0px, 0px) scale(1)' },
          ],
          {
            duration: MORPH_MS,
            delay,
            easing: MORPH_EASING,
            fill: 'backwards',
          },
          { flies: true },
        );
        continue;
      }

      const delay = morphDelay(index++);
      animateNode(
        node,
        [
          { opacity: 0, transform: 'scale(0.94)' },
          { opacity: 1, transform: 'scale(1)' },
        ],
        {
          duration: MORPH_ENTER_MS,
          delay,
          easing: MORPH_EASING,
          fill: 'backwards',
        },
      );
      let card = null;
      try {
        card = typeof node.closest === 'function' ? node.closest('[data-morph-card]') : null;
      } catch {
        card = null;
      }
      if (!card || typeof card.querySelectorAll !== 'function') continue;
      for (const textNode of card.querySelectorAll('[data-morph-text]')) {
        animateNode(
          textNode,
          [{ opacity: 0 }, { opacity: 1 }],
          {
            duration: MORPH_TEXT_MS,
            delay: delay + MORPH_TEXT_DELAY_MS,
            easing: 'ease-out',
            fill: 'backwards',
          },
        );
      }
    }
  } catch {
    try {
      stopActive();
    } catch {
      // ignore cleanup failures
    }
    if (!changed) {
      try {
        applyChange();
      } catch {
        // never throw into the caller
      }
    }
  }
}
