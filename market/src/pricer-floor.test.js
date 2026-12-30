import assert from 'node:assert/strict';
import test from 'node:test';

import {
  DEFAULT_STRATEGY,
  formatLocal,
  LOWEST_AUTO_PRICE_PKN,
  normalizeStrategy,
  pknToLocal,
  strategyFloor,
  strategyTarget,
} from './pricer.js';

// The same table as `pricing.rs` `lowest_price_cases`: a comp always gives a
// price, and no comp still gives none.
const CASES = [
  // Match, undercut 2 PKN, 2 PKN above: a comp always gives a price.
  [1.0, {}, 4.0],
  [1.0, { action: 'undercut', amountPkn: 2 }, 4.0],
  [1.0, { action: 'premium', amountPkn: 2 }, 4.0],
  [3.0, {}, 4.0],
  [3.0, { action: 'undercut', amountPkn: 2 }, 4.0],
  [3.0, { action: 'premium', amountPkn: 2 }, 5.0],
  [4.0, {}, 4.0],
  [4.0, { action: 'undercut', amountPkn: 2 }, 4.0],
  [4.0, { action: 'premium', amountPkn: 2 }, 6.0],
  [5.0, {}, 5.0],
  // The case the rule is named for: 5 undercut by 2 is 4, not 3.
  [5.0, { action: 'undercut', amountPkn: 2 }, 4.0],
  [5.0, { action: 'premium', amountPkn: 2 }, 7.0],
  [6.0, {}, 6.0],
  [6.0, { action: 'undercut', amountPkn: 2 }, 4.0],
  [6.0, { action: 'premium', amountPkn: 2 }, 8.0],
  [22.0, {}, 22.0],
  [22.0, { action: 'undercut', amountPkn: 2 }, 20.0],
  [22.0, { action: 'premium', amountPkn: 2 }, 24.0],
  // The stored minimum: under 4 it behaves as 4, over 4 it holds.
  [3.0, { minPkn: 0 }, 4.0],
  [3.0, { minPkn: 1 }, 4.0],
  [3.0, { minPkn: 4 }, 4.0],
  [3.0, { minPkn: 10 }, 10.0],
  [6.0, { minPkn: 10 }, 10.0],
  [12.0, { minPkn: 10 }, 12.0],
  // Each rounding, with the floor free and with the floor binding.
  [5.6, { rounding: 'none' }, 5.6],
  [5.6, { rounding: 'integer' }, 6.0],
  [5.6, { rounding: 'down' }, 5.0],
  [5.6, { rounding: 'up' }, 6.0],
  [3.6, { rounding: 'none' }, 4.0],
  [3.6, { rounding: 'integer' }, 4.0],
  [3.6, { rounding: 'down' }, 4.0],
  [3.6, { rounding: 'up' }, 4.0],
  [3.6, { rounding: 'down', minPkn: 10 }, 10.0],
  // An undercut still undercuts whenever the floor lets it.
  [22.0, { action: 'undercut', amountPct: 10 }, 19.8],
  [22.0, { action: 'undercut', amountPkn: 2, minPkn: 20 }, 20.0],
  [6.5, { action: 'undercut', amountPct: 0.05, rounding: 'integer' }, 4.5],
];

test('the lowest automatic price holds on every case', () => {
  for (const [comp, strategy, target] of CASES) {
    assert.equal(strategyTarget(comp, strategy), target, `comp ${comp} under ${JSON.stringify(strategy)}`);
  }
});

test('a comp that does not exist is still no price', () => {
  for (const strategy of [{}, { minPkn: 1 }, { action: 'undercut', amountPkn: 30 }]) {
    assert.equal(strategyTarget(null, strategy), null, JSON.stringify(strategy));
    assert.equal(strategyTarget(0, strategy), null, JSON.stringify(strategy));
  }
});

test('the stored minimum keeps its value and behaves as the floor', () => {
  assert.equal(LOWEST_AUTO_PRICE_PKN, 4);
  // 4 PKN is two euro cents, and it is what a new strategy starts at. This is the
  // amount the editor prints under the field.
  assert.equal(pknToLocal(LOWEST_AUTO_PRICE_PKN), 0.02);
  assert.equal(formatLocal(pknToLocal(LOWEST_AUTO_PRICE_PKN)), '€0.02');
  assert.equal(DEFAULT_STRATEGY.minPkn, LOWEST_AUTO_PRICE_PKN);
  assert.equal(normalizeStrategy(DEFAULT_STRATEGY).minPkn, 4);
  // A saved rule keeps what the seller stored and reads it as at least 4.
  assert.equal(normalizeStrategy({ minPkn: 1 }).minPkn, 1);
  assert.equal(strategyFloor({ minPkn: 1 }), 4);
  assert.equal(strategyFloor({}), 4);
  assert.equal(strategyFloor({ minPkn: 10 }), 10);
});
