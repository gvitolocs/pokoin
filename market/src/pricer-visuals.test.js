import test from 'node:test';
import assert from 'node:assert/strict';
import {
  STRATEGY_COLORS,
  STRATEGY_ICONS,
  normalizeStrategy,
  strategyColorHex,
} from './pricer.js';

test('normalizeStrategy keeps valid icon and 8-color Night Space palette choice', () => {
  assert.equal(STRATEGY_COLORS.length, 8);
  assert.equal(STRATEGY_ICONS.length, 8);
  const kept = normalizeStrategy({ name: 'Fast', source: 'pokoin', action: 'undercut', icon: 'flame', color: 'violet' });
  assert.equal(kept.icon, 'flame');
  assert.equal(kept.color, 'violet');
  assert.equal(strategyColorHex(kept.color, kept.action), '#c084fc');

  const sanitized = normalizeStrategy({ name: 'Bad', source: 'pokoin', action: 'premium', icon: 'nope', color: 'neon-pink' });
  assert.equal(sanitized.icon, 'auto');
  assert.equal(sanitized.color, '');
  assert.equal(strategyColorHex(sanitized.color, sanitized.action), '#fb923c');
});
