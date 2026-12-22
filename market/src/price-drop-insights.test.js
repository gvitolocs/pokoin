import test from 'node:test';
import assert from 'node:assert/strict';
import {
  buildDropChartStats,
  buildSparklineGeometry,
  resolvePokoDropOpinion,
} from './price-drop-insights.js';

test('buildDropChartStats extracts neutral series and computes floor comparison', () => {
  const history = {
    cardmarketOffers: {
      series: [{
        condition: 'NM',
        days: [
          { day: '2026-11-01', lowestPkn: 1000 },
          { day: '2026-11-15', lowestPkn: 980 },
          { day: '2026-12-01', lowestPkn: 950 },
          { day: '2026-12-15', lowestPkn: 960 },
        ],
      }],
    },
  };
  const stats = buildDropChartStats(history, {
    condition: 'NM',
    language: 'EN',
    days: 90,
    newPricePkn: 780,
    now: new Date('2026-12-22T00:00:00Z'),
  });
  assert.ok(stats);
  assert.equal(stats.label, 'Market floor');
  assert.equal(stats.lowPkn, 950);
  assert.equal(stats.highPkn, 1000);
  assert.ok(stats.vsLowPct < -15);
});

test('resolvePokoDropOpinion upgrades sparse verdict to likely_downballed when breaking chart floor', () => {
  const verdict = resolvePokoDropOpinion(
    { dropPct: 22, insights: { verdict: 'unclear', recommendedAction: 'restore' } },
    { vsLowPct: -18.5, trendPct: -2.0 },
  );
  assert.equal(verdict.verdict, 'likely_downballed');
  assert.equal(verdict.badge, 'Likely downballed');
  assert.equal(verdict.recommendedAction, 'restore');
  assert.equal(verdict.tone, 'danger');
  assert.match(verdict.opinion, /downballed/i);
  assert.doesNotMatch(verdict.opinion, /cardmarket|cardtrader/i);
});

test('buildSparklineGeometry produces smooth Bezier path and old/new reference Y coordinates', () => {
  const geom = buildSparklineGeometry(
    [
      { day: '2026-12-01', pkn: 1000 },
      { day: '2026-12-10', pkn: 980 },
      { day: '2026-12-20', pkn: 950 },
    ],
    { oldPricePkn: 1000, newPricePkn: 800 },
  );
  assert.ok(geom);
  assert.match(geom.linePath, /^M .* C /);
  assert.ok(geom.areaPath.endsWith('Z'));
  assert.ok(geom.oldY < geom.newY);
});
