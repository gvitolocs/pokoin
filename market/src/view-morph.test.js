import assert from 'node:assert/strict';
import test from 'node:test';

import {
  MORPH_EASING,
  MORPH_MAX_DELAY_MS,
  MORPH_MS,
  MORPH_STAGGER_MS,
  MORPH_TEXT_DELAY_MS,
  enteringKeys,
  morphDelay,
  morphTransform,
  morphView,
  movingKeys,
  rectMoved,
  touchesViewport,
} from './view-morph.js';

test('morphDelay staggers cards by 14ms and caps at 160ms', () => {
  assert.equal(morphDelay(0), 0);
  assert.equal(morphDelay(1), MORPH_STAGGER_MS);
  assert.equal(morphDelay(4), 56);
  assert.equal(morphDelay(11), 154);
  assert.equal(morphDelay(12), MORPH_MAX_DELAY_MS);
  assert.equal(morphDelay(999), MORPH_MAX_DELAY_MS);
  assert.equal(morphDelay(-3), 0);
  assert.equal(morphDelay('nope'), 0);
});

test('touchesViewport includes boxes within the 200px margin only', () => {
  const view = [1000, 800];
  assert.equal(touchesViewport({ left: 0, top: 0, right: 100, bottom: 100 }, ...view), true);
  // 150px above the viewport still touches the margin.
  assert.equal(touchesViewport({ left: 0, top: -250, right: 100, bottom: -150 }, ...view), true);
  // 250px above is outside.
  assert.equal(touchesViewport({ left: 0, top: -350, right: 100, bottom: -250 }, ...view), false);
  // Just past the right edge within 200px.
  assert.equal(touchesViewport({ left: 1100, top: 0, right: 1200, bottom: 100 }, ...view), true);
  assert.equal(touchesViewport({ left: 1300, top: 0, right: 1400, bottom: 100 }, ...view), false);
  assert.equal(touchesViewport(null, ...view), false);
});

test('morphTransform translates from the old rect onto the new rect', () => {
  assert.equal(
    morphTransform({ left: 10, top: 20 }, { left: 110, top: 320 }),
    'translate(-100px, -300px) scale(1)',
  );
  assert.equal(
    morphTransform({ left: 5.555, top: 0 }, { left: 5.555, top: 12.345 }),
    'translate(0px, -12.34px) scale(1)',
  );
  assert.equal(
    morphTransform({ left: 7, top: 8 }, { left: 7, top: 8 }),
    'translate(0px, 0px) scale(1)',
  );
  assert.equal(rectMoved({ left: 0, top: 0 }, { left: 0, top: 0 }), false);
  assert.equal(rectMoved({ left: 0, top: 0 }, { left: 0.2, top: 0.2 }), false);
  assert.equal(rectMoved({ left: 0, top: 0 }, { left: 0, top: 24 }), true);
  assert.equal(
    morphTransform({ left: 0, top: 0, width: 80 }, { left: 0, top: 0, width: 240 }),
    'translate(0px, 0px) scale(0.333)',
    'a small row picture grows into its tile',
  );
});

test('movingKeys and enteringKeys split moved cards from new ones', () => {
  const before = new Map([
    ['a', { left: 0, top: 0 }],
    ['b', { left: 10, top: 10 }],
    ['c', { left: 20, top: 20 }],
  ]);
  const after = new Map([
    ['a', { left: 0, top: 0 }],
    ['b', { left: 10, top: 60 }],
    ['d', { left: 30, top: 30 }],
  ]);
  assert.deepEqual(movingKeys(before, after), ['b']);
  assert.deepEqual(enteringKeys(before, after), ['d']);
  assert.deepEqual(movingKeys({ a: { left: 0, top: 0 } }, { a: { left: 0, top: 10 } }), ['a']);
  assert.deepEqual(enteringKeys({}, null), []);
});

function fakeNode(key, rect, { text = false } = {}) {
  const styles = new Map();
  const node = {
    key,
    rect,
    animations: [],
    style: {
      setProperty(name, value, priority = '') {
        styles.set(name, { value, priority });
      },
      getPropertyValue(name) {
        return styles.get(name)?.value || '';
      },
      getPropertyPriority(name) {
        return styles.get(name)?.priority || '';
      },
      removeProperty(name) {
        styles.delete(name);
      },
      _styles: styles,
    },
    getAttribute(name) {
      return name === 'data-morph' ? key : null;
    },
    getBoundingClientRect() {
      return {
        left: rect.left,
        top: rect.top,
        right: rect.left + 100,
        bottom: rect.top + 140,
        width: 100,
        height: 140,
      };
    },
    animate(keyframes, options) {
      const animation = {
        keyframes,
        options,
        canceled: false,
        onfinish: null,
        oncancel: null,
        cancel() {
          animation.canceled = true;
          animation.oncancel?.();
        },
      };
      node.animations.push(animation);
      return animation;
    },
    closest(selector) {
      if (selector === '[data-morph-card]') return text ? node.card : null;
      return null;
    },
    querySelectorAll(selector) {
      if (selector === '[data-morph-text]' && text) return node.card.textNodes;
      return [];
    },
  };
  if (text) {
    node.card = {
      textNodes: [fakeNode(`${key}:text`)],
      querySelectorAll(selector) {
        return selector === '[data-morph-text]' ? node.card.textNodes : [];
      },
    };
  }
  return node;
}

function fakeRoot(nodes) {
  return {
    childElementCount: nodes.length,
    nodes,
    querySelectorAll(selector) {
      return selector === '[data-morph]' ? this.nodes : [];
    },
  };
}

function withDom(fn) {
  const prevWindow = globalThis.window;
  const prevElement = globalThis.Element;
  const prevGetComputedStyle = globalThis.getComputedStyle;
  globalThis.window = {
    innerWidth: 1000,
    innerHeight: 800,
    matchMedia: () => ({ matches: false }),
    scrollBy() {},
  };
  globalThis.Element = class {};
  globalThis.Element.prototype.animate = function animate() {};
  globalThis.getComputedStyle = () => ({ overflowY: 'visible' });
  try {
    return fn();
  } finally {
    if (prevWindow === undefined) delete globalThis.window;
    else globalThis.window = prevWindow;
    if (prevElement === undefined) delete globalThis.Element;
    else globalThis.Element = prevElement;
    if (prevGetComputedStyle === undefined) delete globalThis.getComputedStyle;
    else globalThis.getComputedStyle = prevGetComputedStyle;
  }
}

test('morphView switches without animating when reduced motion is requested', () => {
  withDom(() => {
    const node = fakeNode('a', { left: 0, top: 0 });
    const root = fakeRoot([node]);
    let calls = 0;
    morphView(root, () => { calls += 1; }, { reducedMotion: true });
    assert.equal(calls, 1);
    assert.equal(node.animations.length, 0);
  });
});

test('morphView animates moved cards, enters new cards and fades their text', () => {
  withDom(() => {
    const oldA = fakeNode('a', { left: 10, top: 20 });
    const root = fakeRoot([oldA]);
    const newA = fakeNode('a', { left: 100, top: 200 });
    const newB = fakeNode('b', { left: 20, top: 40 }, { text: true });
    const bText = newB.card.textNodes[0];

    morphView(root, () => {
      root.nodes = [newA, newB];
    });

    assert.equal(newA.animations.length, 1);
    assert.deepEqual(newA.animations[0].keyframes, [
      { transform: 'translate(-90px, -180px) scale(1)' },
      { transform: 'translate(0px, 0px) scale(1)' },
    ]);
    assert.equal(newA.animations[0].options.duration, MORPH_MS);
    assert.equal(newA.animations[0].options.easing, MORPH_EASING);
    assert.equal(newA.animations[0].options.delay, 0);
    assert.equal(newA.style.getPropertyValue('transform-origin'), 'top left');

    assert.equal(newB.animations.length, 1);
    assert.equal(newB.animations[0].keyframes[0].opacity, 0);
    assert.equal(newB.animations[0].options.duration, 260);
    assert.equal(newB.animations[0].options.delay, MORPH_STAGGER_MS);
    assert.equal(bText.animations.length, 1);
    assert.equal(bText.animations[0].keyframes[0].opacity, 0);
    assert.equal(
      bText.animations[0].options.delay,
      MORPH_STAGGER_MS + MORPH_TEXT_DELAY_MS,
    );

    // Finishing removes the inline origin it set.
    newA.animations[0].onfinish?.();
    assert.equal(newA.style.getPropertyValue('transform-origin'), '');
  });
});

test('a second switch cancels running animations and cleans their inline styles', () => {
  withDom(() => {
    const oldA = fakeNode('a', { left: 10, top: 20 });
    const root = fakeRoot([oldA]);
    const movedA = fakeNode('a', { left: 100, top: 200 });

    morphView(root, () => {
      root.nodes = [movedA];
    });
    assert.equal(movedA.animations.length, 1);
    assert.equal(movedA.style.getPropertyValue('transform-origin'), 'top left');

    const nextA = fakeNode('a', { left: 50, top: 60 });
    morphView(root, () => {
      root.nodes = [nextA];
    });
    assert.equal(movedA.animations[0].canceled, true);
    assert.equal(movedA.style.getPropertyValue('transform-origin'), '');
    assert.equal(nextA.animations.length, 1);
    assert.deepEqual(nextA.animations[0].keyframes[0], {
      transform: 'translate(50px, 140px) scale(1)',
    });
  });
});

test('a throwing change never escapes morphView', () => {
  withDom(() => {
    const root = fakeRoot([fakeNode('a', { left: 0, top: 0 })]);
    assert.doesNotThrow(() => {
      morphView(root, () => { throw new Error('boom'); });
    });
  });
});
