import test from 'node:test';
import assert from 'node:assert/strict';
import { sparkline, sparklineGeometry, sparklineIndexAt } from './portfolio-sparkline.js';

const DAYS = [
  { date: '2026-11-16', totalPkn: 10000 },
  { date: '2026-11-25', totalPkn: 8500 },
  { date: '2026-12-05', totalPkn: 11200 },
  { date: '2026-12-15', totalPkn: 12400 },
];

test('sparklineGeometry builds smooth line and closed area paths with min/max bounds', () => {
  assert.equal(sparklineGeometry([]), null);
  assert.equal(sparklineGeometry([DAYS[0]]), null);
  const geo = sparklineGeometry(DAYS);
  assert.equal(geo.coords.length, 4);
  assert.equal(geo.min, 8500);
  assert.equal(geo.minIndex, 1);
  assert.equal(geo.max, 12400);
  assert.equal(geo.maxIndex, 3);
  assert.ok(geo.linePath.startsWith('M '));
  assert.ok(geo.areaPath.endsWith(' Z'));
  assert.equal(geo.last.value, 12400);
  assert.ok(sparkline(DAYS).split(' ').length === 4);
});

test('sparklineGeometry handles flat series without NaN and sparklineIndexAt clamps safely', () => {
  const flat = [
    { date: '2026-12-14', totalPkn: 5000 },
    { date: '2026-12-15', totalPkn: 5000 },
  ];
  const geo = sparklineGeometry(flat);
  assert.equal(geo.coords[0].y, geo.coords[1].y);
  assert.equal(Number.isFinite(geo.coords[0].y), true);
  assert.equal(sparklineIndexAt(4, -0.2), 0);
  assert.equal(sparklineIndexAt(4, 0.34), 1);
  assert.equal(sparklineIndexAt(4, 1.5), 3);
});
