import assert from 'node:assert/strict';
import test from 'node:test';
import {
  cardOwnershipKeys,
  collectionOwnedCardIds,
  computeSetOwnership,
  isCardOwned,
  listedOwnedCardIds,
  unionIdSets,
} from './set-ownership.js';

test('cardOwnershipKeys deduplicates id, card_id, and blueprintId cleanly', () => {
  assert.deepEqual(cardOwnershipKeys({ id: '665868', card_id: '665868', blueprintId: '332934' }), ['665868', '332934']);
  assert.deepEqual(cardOwnershipKeys(null), []);
});

test('collectionOwnedCardIds ignores zero-quantity rows and listedOwnedCardIds ignores inactive rows', () => {
  const col = collectionOwnedCardIds([
    { cardId: '100', quantity: 2 },
    { cardId: '200', quantity: 0 },
    { blueprintId: '300', quantity: 1 },
  ]);
  assert.deepEqual([...col].sort(), ['100', '300']);

  const listed = listedOwnedCardIds([
    { cardId: '100', status: 'active', quantityAvailable: 1 },
    { card_id: '400', status: 'paused', quantity_available: 3 },
    { cardId: '500', status: 'sold', quantityAvailable: 1 },
    { cardId: '600', status: 'active', quantityAvailable: 0 },
  ]);
  assert.deepEqual([...listed].sort(), ['100', '400']);
  assert.deepEqual([...unionIdSets(col, listed)].sort(), ['100', '300', '400']);
});

test('computeSetOwnership counts distinct set cards across collection and listings without double-counting', () => {
  const setCards = [
    { id: '100' },
    { id: '200' },
    { id: '300' },
    { id: '400' },
  ];
  const ownership = {
    ownedIds: new Set(['100', '300', '999']),
    collectionIds: new Set(['100', '999']),
    listedIds: new Set(['100', '300']),
  };
  assert.equal(isCardOwned(setCards[0], ownership.ownedIds), true);
  assert.equal(isCardOwned(setCards[1], ownership.ownedIds), false);
  assert.deepEqual(computeSetOwnership(setCards, ownership), {
    owned: 2,
    total: 4,
    percent: 50,
    complete: false,
    inCollection: 1,
    inListings: 2,
  });
});

test('computeSetOwnership reports 0 owned for empty ownership and complete when all cards are owned', () => {
  const setCards = [{ id: '1' }, { id: '2' }];
  assert.deepEqual(computeSetOwnership(setCards, {}), {
    owned: 0,
    total: 2,
    percent: 0,
    complete: false,
    inCollection: 0,
    inListings: 0,
  });
  assert.deepEqual(computeSetOwnership(setCards, { ownedIds: new Set(['1', '2']) }), {
    owned: 2,
    total: 2,
    percent: 100,
    complete: true,
    inCollection: 0,
    inListings: 0,
  });
});
