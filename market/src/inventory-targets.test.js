import test from 'node:test';
import assert from 'node:assert/strict';
import {
  defaultInventoryTargets,
  inventoryTargetsLabel,
  inventoryTargetsPrefix,
} from './inventory-targets.js';

test('inventoryTargetsPrefix formats inline action prefix before target buttons', () => {
  assert.equal(inventoryTargetsPrefix({ cards: 1 }, { intent: 'list', verb: 'Add' }), 'Add 1 card to');
  assert.equal(inventoryTargetsPrefix({ cards: 5 }, { intent: 'list', verb: 'Add' }), 'Add 5 cards to');
  assert.equal(inventoryTargetsPrefix({ cards: 0 }, { intent: 'list', verb: 'Add' }), 'Add 0 cards to');
  assert.equal(inventoryTargetsPrefix({ cards: 1 }, { intent: 'list', verb: 'List' }), 'List card on');
  assert.equal(inventoryTargetsPrefix({ cards: 3 }, { intent: 'list', verb: 'List' }), 'List 3 cards on');
  assert.equal(inventoryTargetsPrefix({ cards: 2 }, { intent: 'collection', verb: 'Add' }), 'Add 2 cards to collection');
});

test('defaultInventoryTargets and inventoryTargetsLabel remain intact', () => {
  assert.deepEqual(defaultInventoryTargets(true), { pokoin: true, cardtrader: true });
  assert.deepEqual(defaultInventoryTargets(false), { pokoin: true, cardtrader: false });
  assert.equal(
    inventoryTargetsLabel({ cards: 1 }, { intent: 'list', verb: 'Add', targets: { pokoin: true, cardtrader: true } }),
    'Add 1 card to Pokoin + CardTrader',
  );
});
