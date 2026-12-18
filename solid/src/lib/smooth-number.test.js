import test from 'node:test';
import assert from 'node:assert/strict';
import { interpolateSmoothNumber } from './smooth-number.js';

test('interpolateSmoothNumber eases monotonically and lands exactly on target', () => {
  const mid = interpolateSmoothNumber(10, 110, 130, 260);
  assert.ok(mid > 80 && mid < 110, `expected cubic ease-out midpoint >80, got ${mid}`);
  assert.equal(interpolateSmoothNumber(10, 110, 260, 260), 110);
  assert.equal(interpolateSmoothNumber(10, 110, 500, 260), 110);
});

test('interpolateSmoothNumber snaps immediately for tiny deltas or zero duration', () => {
  assert.equal(interpolateSmoothNumber(91.95, 91.952, 10, 260, 0.005), 91.952);
  assert.equal(interpolateSmoothNumber(10, 50, 0, 0), 50);
  assert.equal(interpolateSmoothNumber(Number.NaN, 42, 50, 260), 42);
  assert.equal(interpolateSmoothNumber(10, Number.NaN, 50, 260), 0);
});
