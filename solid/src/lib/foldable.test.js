import test from 'node:test';
import assert from 'node:assert/strict';
import { classifyFoldViewport } from './foldable.js';

test('classifyFoldViewport detects narrow outer cover screens (Z Fold 344px, Pixel Fold 360px)', () => {
  assert.deepEqual(
    classifyFoldViewport({ width: 344, height: 882 }),
    { mode: 'cover', posture: 'continuous', hinge: 'none', segments: 1 },
  );
  assert.deepEqual(
    classifyFoldViewport({ width: 360, height: 800 }),
    { mode: 'cover', posture: 'continuous', hinge: 'none', segments: 1 },
  );
});

test('classifyFoldViewport detects unfolded near-square inner displays (Z Fold 768x904, Pixel Fold 841x701)', () => {
  assert.deepEqual(
    classifyFoldViewport({ width: 768, height: 904 }),
    { mode: 'unfolded', posture: 'continuous', hinge: 'none', segments: 1 },
  );
  assert.deepEqual(
    classifyFoldViewport({ width: 841, height: 701 }),
    { mode: 'unfolded', posture: 'continuous', hinge: 'none', segments: 1 },
  );
});

test('classifyFoldViewport detects book posture (2 horizontal viewport segments / vertical hinge)', () => {
  const state = classifyFoldViewport({
    width: 1114,
    height: 720,
    posture: 'folded',
    segments: [
      { left: 0, top: 0, width: 540, height: 720 },
      { left: 574, top: 0, width: 540, height: 720 },
    ],
  });
  assert.deepEqual(state, { mode: 'book', posture: 'folded', hinge: 'vertical', segments: 2 });
});

test('classifyFoldViewport detects tabletop / flex posture (2 vertical viewport segments / horizontal hinge)', () => {
  const state = classifyFoldViewport({
    width: 412,
    height: 915,
    posture: 'folded',
    segments: [
      { left: 0, top: 0, width: 412, height: 440 },
      { left: 0, top: 475, width: 412, height: 440 },
    ],
  });
  assert.deepEqual(state, { mode: 'tabletop', posture: 'folded', hinge: 'horizontal', segments: 2 });
});

test('classifyFoldViewport keeps standard phones and desktops unchanged', () => {
  assert.equal(classifyFoldViewport({ width: 393, height: 852 }).mode, 'phone');
  assert.equal(classifyFoldViewport({ width: 1440, height: 900 }).mode, 'desktop');
});
