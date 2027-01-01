import { test } from 'node:test';
import assert from 'node:assert/strict';
import { cardOwnership, deckOwnership } from './deck-owned.js';

test('cardOwnership classifies exact, other printing, partial, and missing', () => {
  const printings = [
    ['100', 'OP01-016', 'Romance Dawn', ''],
    ['200', 'OP01-016', 'Alt Art', ''],
    ['300', 'OP01-016', 'Promo', ''],
  ];

  // All owned exact.
  const exact = cardOwnership('100', printings, new Map([['100', 4]]), 4);
  assert.equal(exact.status, 'owned_exact');
  assert.equal(exact.exact, 4);
  assert.equal(exact.other, 0);
  assert.equal(exact.missing, 0);

  // Exact + another printing covers the need.
  const mixed = cardOwnership('100', printings, { 100: 1, 200: 2, 300: 2 }, 4);
  assert.equal(mixed.status, 'owned_other');
  assert.equal(mixed.exact, 1);
  assert.equal(mixed.other, 3);
  assert.equal(mixed.missing, 0);

  // Partial ownership leaves missing copies.
  const partial = cardOwnership('100', printings, [{ cardId: '200', count: 2 }], 4);
  assert.equal(partial.status, 'partial');
  assert.equal(partial.exact, 0);
  assert.equal(partial.other, 2);
  assert.equal(partial.missing, 2);

  // Completely missing.
  const missing = cardOwnership('100', printings, {}, 4);
  assert.equal(missing.status, 'missing');
  assert.equal(missing.missing, 4);
});

test('deckOwnership pools copies across lines and skips bench', () => {
  const byKey = new Map([
    ['OP01-016', { key: 'OP01-016', cardId: '100', printings: [['100'], ['200']] }],
  ]);
  const deck = {
    items: [
      { key: 'OP01-016', cardId: '100', section: 'main', qty: 3 },
      { key: 'OP01-016', cardId: '200', section: 'main', qty: 2 },
      { key: 'OP01-016', cardId: '100', section: 'bench', qty: 1 },
    ],
  };

  // Own 2 of printing 100 and 1 of printing 200 (3 total across 5 needed).
  // Line 1 consumes both 100s (exact) and the 200 (other); line 2 is missing 2.
  const res = deckOwnership(deck, { byKey }, { 100: 2, 200: 1 });
  assert.equal(res.needed, 5);
  assert.equal(res.exact, 2);
  assert.equal(res.other, 1);
  assert.equal(res.missing, 2);
  assert.equal(res.missingItems.length, 1);
  assert.equal(res.missingItems[0].qty, 2);
});
