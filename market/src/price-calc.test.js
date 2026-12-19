import test from 'node:test';
import assert from 'node:assert/strict';
import { evaluatePriceExpression, hasPriceExpression } from './price-calc.js';
import { listingPriceToPkn, parseListAmount } from './pkn.js';
import { priceFieldCommit } from './scan-pricing.js';

test('evaluatePriceExpression handles percentage markups, discounts, and chains', () => {
  assert.ok(Math.abs(evaluatePriceExpression('7.59 + 10%') - 8.349) < 1e-9);
  assert.ok(Math.abs(evaluatePriceExpression('7.59 - 10%') - 6.831) < 1e-9);
  assert.ok(Math.abs(evaluatePriceExpression('7,59 + 10%') - 8.349) < 1e-9);
  assert.ok(Math.abs(evaluatePriceExpression('20 + 25% - 10%') - 22.5) < 1e-9);
  assert.ok(Math.abs(evaluatePriceExpression('100 * 15%') - 15) < 1e-9);
  assert.ok(Math.abs(evaluatePriceExpression('100 / 80%') - 125) < 1e-9);
});

test('evaluatePriceExpression handles arithmetic, parentheses, unicode ops, and currency symbols', () => {
  assert.equal(evaluatePriceExpression('12.50 + 3.25'), 15.75);
  assert.equal(evaluatePriceExpression('15 * 2'), 30);
  assert.equal(evaluatePriceExpression('15 x 2'), 30);
  assert.equal(evaluatePriceExpression('15 × 2'), 30);
  assert.equal(evaluatePriceExpression('(10 + 5) * 1.2'), 18);
  assert.ok(Math.abs(evaluatePriceExpression('40 ÷ 3') - (40 / 3)) < 1e-9);
  assert.ok(Math.abs(evaluatePriceExpression('€7.59 + 10%') - 8.349) < 1e-9);
});

test('evaluatePriceExpression rejects invalid, zero, or negative results', () => {
  assert.equal(evaluatePriceExpression(''), null);
  assert.equal(evaluatePriceExpression('abc'), null);
  assert.equal(evaluatePriceExpression('10 / 0'), null);
  assert.equal(evaluatePriceExpression('10 - 10'), null);
  assert.equal(evaluatePriceExpression('5 - 10'), null);
  assert.equal(evaluatePriceExpression('7.59 +'), null);
  assert.equal(evaluatePriceExpression('(10 + 5'), null);
});

test('parseListAmount, listingPriceToPkn, and priceFieldCommit evaluate inline expressions', () => {
  assert.equal(hasPriceExpression('7.59 + 10%'), true);
  assert.equal(hasPriceExpression('7.59'), false);
  assert.ok(Math.abs(parseListAmount('7.59 + 10%') - 8.349) < 1e-9);
  assert.equal(listingPriceToPkn('10 + 10%', 'EUR'), 2200);
  const eurCommit = priceFieldCommit({ pricePkn: 1518, priceSuggested: false }, '7.59 + 10%', 'EUR');
  assert.equal(eurCommit.action, 'set');
  assert.equal(eurCommit.pricePkn, Math.round(8.349 / 0.005));
  const pknCommit = priceFieldCommit({ pricePkn: 1000, priceSuggested: false }, '1000 + 10%', 'PKN');
  assert.equal(pknCommit.action, 'set');
  assert.equal(pknCommit.pricePkn, 1100);
});
