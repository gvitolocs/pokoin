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

test('Zero pro and Zero normal select their own Zero map independently', () => {
  const both = {
    ...COMP,
    ctMatchZeroNormal: { CLFE: { grossPkn: 300, pkn: 274, offers: 3 } },
  };
  const zeroPro = { source: 'cardtrader', basis: 'offers', zeroOnly: true, zeroSeller: 'pro', action: 'match', match: { ...MATCH_EXACT } };
  const zeroNormal = { source: 'cardtrader', basis: 'offers', zeroOnly: true, zeroSeller: 'normal', action: 'match', match: { ...MATCH_EXACT } };
  assert.equal(normalizeStrategy(zeroPro).zeroSeller, 'pro');
  assert.equal(normalizeStrategy(zeroNormal).zeroSeller, 'normal');
  assert.equal(normalizeStrategy({ ...zeroNormal, zeroOnly: false }).zeroSeller, 'pro');
  assert.equal(strategyComp(both, zeroPro), 340);
  assert.equal(strategyComp(both, zeroNormal), 274);
  assert.equal(strategyComp(both, { ...zeroNormal, feeExclusive: false }), 300);
  assert.equal(strategyComp(COMP, zeroNormal), null, 'never falls back to pro Zero');
});

test('Zero all selects ctMatchZeroAll across pro and normal Zero sellers', () => {
  const allComp = {
    ...COMP,
    ctMatchZeroNormal: { CLFE: { grossPkn: 300, pkn: 274, offers: 3 } },
    ctMatchZeroAll: { CLFE: { grossPkn: 300, pkn: 274, offers: 5 } },
  };
  const zeroAll = { source: 'cardtrader', basis: 'offers', zeroOnly: true, zeroSeller: 'all', action: 'match', match: { ...MATCH_EXACT } };
  assert.equal(normalizeStrategy(zeroAll).zeroSeller, 'all');
  assert.equal(normalizeStrategy({ ...zeroAll, zeroOnly: false }).zeroSeller, 'pro');
  assert.equal(strategyComp(allComp, zeroAll), 274);
  assert.equal(strategyComp(allComp, { ...zeroAll, feeExclusive: false }), 300);
  assert.equal(strategyComp(COMP, zeroAll), null, 'never falls back to pro-only map');
});
