import assert from 'node:assert/strict';
import test from 'node:test';
import {
  evaluateLandingSnapshot,
  evaluateMarketplaceSnapshot,
} from '../../scripts/pokoin-marketplace-probe.mjs';

test('evaluateMarketplaceSnapshot catches the Solid 2.0 Binder Jam crash even on HTTP 200', () => {
  const failures = evaluateMarketplaceSnapshot({
    status: 200,
    exceptions: ["TypeError: Cannot read properties of undefined (reading 'effect')"],
    consoleErrors: ['[REACTIVITY_HALTED]'],
    bodyText: 'POKOIN · PAGE ERROR\nSomething went wrong loading this page.\nBinder Jam',
    loadedImgs: 2,
  });
  assert.ok(failures.some((f) => f.includes('JS exception')));
  assert.ok(failures.some((f) => f.includes('reactivity halted')));
  assert.ok(failures.some((f) => f.includes('crash screen')));
  assert.ok(failures.some((f) => f.includes('loaded images')));
});

test('evaluateMarketplaceSnapshot passes a healthy hydrated marketplace', () => {
  const failures = evaluateMarketplaceSnapshot({
    status: 200,
    exceptions: [],
    consoleErrors: [],
    bodyText: 'Pokoin Marketplace New cards Best sellers',
    loadedImgs: 77,
  });
  assert.deepEqual(failures, []);
});

test('evaluateLandingSnapshot catches missing hero or uncaught JS error', () => {
  assert.deepEqual(
    evaluateLandingSnapshot({
      status: 200,
      exceptions: [],
      consoleErrors: [],
      bodyText: 'Your cards. All together. Shop cards Sell your collection',
    }),
    [],
  );
  const bad = evaluateLandingSnapshot({
    status: 200,
    exceptions: ["TypeError: Cannot read properties of undefined (reading 'effect')"],
    consoleErrors: ['[REACTIVITY_HALTED]'],
    bodyText: '',
  });
  assert.ok(bad.length >= 3);
});
