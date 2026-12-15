import assert from 'node:assert/strict';
import test from 'node:test';

import {
  DEFAULT_STRATEGY,
  MATCH_ANY,
  MATCH_EXACT,
  normalizeStrategy,
  strategyComp,
  strategyZeroOnly,
} from './pricer.js';

// The same card: 240 PKN from any professional seller, 360 from one that ships
// through CardTrader Zero.
const COMP = {
  ctMatch: { CLFE: { grossPkn: 240, pkn: 220, offers: 4 }, '': { grossPkn: 180, pkn: 165, offers: 6 } },
  ctMatchZero: { CLFE: { grossPkn: 360, pkn: 340, offers: 2 } },
};

test('only a CardTrader offers rule keeps the Zero-only setting', () => {
  for (const [source, basis, kept] of [
    ['cardtrader', 'offers', true],
    ['cardtrader', 'sold', false],
    ['pokoin', 'offers', false],
    ['cardmarket', 'low', false],
    ['tcgplayer', 'market', false],
  ]) {
    assert.equal(normalizeStrategy({ source, basis, zeroOnly: true }).zeroOnly, kept, `${source} ${basis}`);
    assert.equal(strategyZeroOnly({ source, basis, zeroOnly: true }), kept);
  }
  assert.equal(normalizeStrategy({ source: 'cardtrader', basis: 'offers' }).zeroOnly, false, 'a stored strategy without the field');
  assert.equal(normalizeStrategy({ source: 'cardtrader', basis: 'offers', zeroOnly: 'yes' }).zeroOnly, false);
  assert.equal(normalizeStrategy(DEFAULT_STRATEGY).zeroOnly, false);
});

test('a zero-only strategy prices from the Zero offers and nothing else', () => {
  const zero = { source: 'cardtrader', basis: 'offers', zeroOnly: true, action: 'match', match: { ...MATCH_EXACT } };
  assert.equal(strategyComp(COMP, zero), 340);
  assert.equal(strategyComp(COMP, { ...zero, feeExclusive: false }), 360, 'the ask itself');
  assert.equal(strategyComp({ ctMatch: COMP.ctMatch }, zero), null, 'no Zero map: no price');
  assert.equal(strategyComp(COMP, { ...zero, match: { ...MATCH_ANY } }), null, 'no Zero offer in that copy');
  assert.equal(strategyComp(COMP, { ...zero, zeroOnly: false }), 220, 'without the setting the offers answer');
});
