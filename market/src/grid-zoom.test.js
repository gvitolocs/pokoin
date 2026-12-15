import test from 'node:test';
import assert from 'node:assert/strict';
import {
  clampGridZoom,
  GRID_ZOOM_DEFAULT,
  GRID_ZOOM_KEY,
  GRID_ZOOM_MAX,
  GRID_ZOOM_MIN,
  gridZoomSpec,
  gridZoomStyle,
  readGridZoom,
  writeGridZoom,
} from './grid-zoom.js';

test('grid zoom clamps to 1..9 and grows monotonically to 345px max', () => {
  assert.equal(clampGridZoom(-3), GRID_ZOOM_MIN);
  assert.equal(clampGridZoom(99), GRID_ZOOM_MAX);
  assert.equal(clampGridZoom('not-a-number'), GRID_ZOOM_DEFAULT);
  let prev = 0;
  for (let level = GRID_ZOOM_MIN; level <= GRID_ZOOM_MAX; level += 1) {
    const spec = gridZoomSpec(level);
    assert.equal(spec.level, level);
    assert.ok(spec.tileMinPx > prev, `level ${level} should widen tile`);
    prev = spec.tileMinPx;
  }
  assert.equal(gridZoomSpec(9).tileMinPx, 345);
  assert.equal(gridZoomStyle(7)['--grid-tile-min'], '278px');
});

test('grid zoom persists through storage and falls back safely', () => {
  const map = new Map();
  const storage = {
    getItem: (k) => (map.has(k) ? map.get(k) : null),
    setItem: (k, v) => map.set(k, v),
  };
  assert.equal(readGridZoom(storage), GRID_ZOOM_DEFAULT);
  writeGridZoom(8, storage);
  assert.equal(map.get(GRID_ZOOM_KEY), '8');
  assert.equal(readGridZoom(storage), 8);
  assert.equal(readGridZoom(null), GRID_ZOOM_DEFAULT);
});
