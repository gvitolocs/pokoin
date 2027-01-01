import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  colourBreakdown,
  costCurve,
  deckStats,
  drawChanceByTurn,
  drawOpeningHand,
  hypergeometricAtLeastOne,
  kindBreakdown,
} from './deck-stats.js';

function makeIndex() {
  const byKey = new Map([
    ['C0', { key: 'C0', name: 'Zero', kind: 'event', cost: 0, colors: [] }],
    ['C1', { key: 'C1', name: 'One', kind: 'character', cost: 1, colors: ['Red'] }],
    ['C2', { key: 'C2', name: 'Two', kind: 'character', cost: 2, colors: ['Red', 'Green'] }],
    ['C9', { key: 'C9', name: 'Nine', kind: 'character', cost: 9, colors: ['Green'] }],
    ['L1', { key: 'L1', name: 'Leader', kind: 'leader', cost: null, colors: ['Red'] }],
  ]);
  return { byKey };
}

test('costCurve, colourBreakdown, kindBreakdown, and deckStats', () => {
  const idx = makeIndex();
  const deck = {
    items: [
      { key: 'L1', section: 'leader', qty: 1 },
      { key: 'C0', section: 'main', qty: 2 },
      { key: 'C1', section: 'main', qty: 4 },
      { key: 'C2', section: 'main', qty: 3 },
      { key: 'C9', section: 'main', qty: 1 },
      { key: 'C1', section: 'side', qty: 2 },
    ],
  };

  const curve = costCurve(deck, idx);
  assert.deepEqual(curve.buckets, [2, 4, 3, 0, 0, 0, 0, 1]);
  assert.equal(curve.total, 11);
  assert.equal(curve.withCost, 10);
  assert.equal(curve.avgCost, 1.9);

  assert.deepEqual(colourBreakdown(deck, idx), { Red: 8, Green: 4, Colorless: 2 });
  assert.deepEqual(kindBreakdown(deck, idx), { leader: 1, event: 2, character: 8 });
  assert.equal(deckStats(deck, idx).count, 11);
});

test('drawOpeningHand is deterministic per seed and excludes non-deck sections', () => {
  const idx = makeIndex();
  const deck = {
    items: [
      { key: 'L1', section: 'leader', qty: 1 },
      { key: 'C0', section: 'main', qty: 4 },
      { key: 'C1', section: 'main', qty: 4 },
      { key: 'C2', section: 'main', qty: 4 },
      { key: 'C9', section: 'main', qty: 4 },
      { key: 'C1', section: 'bench', qty: 4 },
    ],
  };

  const h1 = drawOpeningHand(deck, idx, { size: 5, seed: 42 });
  const h2 = drawOpeningHand(deck, idx, { size: 5, seed: 42 });
  const h3 = drawOpeningHand(deck, idx, { size: 5, seed: 43 });

  assert.equal(h1.deckSize, 16);
  assert.equal(h1.hand.length, 5);
  assert.equal(h1.library.length, 11);
  assert.deepEqual(h1.hand.map((c) => c.key), h2.hand.map((c) => c.key));
  assert.notDeepEqual(h1.hand.map((c) => c.key), h3.hand.map((c) => c.key));
});

test('hypergeometricAtLeastOne and drawChanceByTurn match exact values', () => {
  // 4 copies in 60 cards, draw 7: 1 - (56*55*54*53*52*51*50)/(60*59*58*57*56*55*54)
  const expected60 = 1 - (53 * 52 * 51 * 50) / (60 * 59 * 58 * 57);
  assert.ok(Math.abs(hypergeometricAtLeastOne(60, 4, 7) - expected60) < 1e-12);

  // Turn 2 on the play (7 + 1 = 8 cards drawn): 1 - (52*51*50*49)/(60*59*58*57)
  const expectedT2 = 1 - (52 * 51 * 50 * 49) / (60 * 59 * 58 * 57);
  assert.ok(Math.abs(drawChanceByTurn(60, 4, 2) - expectedT2) < 1e-12);

  // Turn 1 on the draw (7 + 1 = 8 cards drawn)
  assert.ok(Math.abs(drawChanceByTurn(60, 4, 1, { onDraw: true }) - expectedT2) < 1e-12);

  // Edge cases and Commander (100 cards) without overflow.
  assert.equal(hypergeometricAtLeastOne(60, 0, 7), 0);
  assert.equal(hypergeometricAtLeastOne(60, 4, 0), 0);
  assert.equal(hypergeometricAtLeastOne(60, 55, 6), 1);
  const cmdOdds = drawChanceByTurn(100, 1, 1);
  assert.ok(Math.abs(cmdOdds - 0.07) < 1e-12);
});
