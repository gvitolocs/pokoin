import test from 'node:test';
import assert from 'node:assert/strict';
import {
  buildExpansionBatchRows,
  buildFulfilmentPipeline,
  buildPickingWave,
  classifyCardRarity,
  computeTaxLedger,
  defaultRarityFloorConfig,
  evaluateRarityFloors,
  extractRecoverableItems,
  formatSequentialSlot,
  ledgerToCsv,
  planBulkStockEdits,
} from './seller-power-tools.js';

test('classifyCardRarity & evaluateRarityFloors flag below-floor listings accurately', () => {
  assert.equal(classifyCardRarity({ rarity: 'Common', cardName: 'Pidgey' }), 'common');
  assert.equal(classifyCardRarity({ rarity: 'Illustration Rare', cardName: 'Snorlax' }), 'illustration_rare');
  assert.equal(classifyCardRarity({ rarity: 'Secret Rare', cardName: 'Charizard' }), 'secret_rare');
  assert.equal(classifyCardRarity({ cardName: 'Umbreon VMAX' }), 'ultra_rare');

  const cfg = defaultRarityFloorConfig();
  const rows = [
    { id: '1', cardName: 'Pidgey', rarity: 'Common', pricePkn: 5, quantityAvailable: 2, status: 'active' },
    { id: '2', cardName: 'Charizard', rarity: 'Secret Rare', pricePkn: 100, quantityAvailable: 1, status: 'active' },
    { id: '3', cardName: 'Snorlax', rarity: 'Illustration Rare', reverse: true, pricePkn: 150, quantityAvailable: 2, status: 'active' },
  ];
  const audit = evaluateRarityFloors(rows, cfg);
  assert.equal(audit.safeCount, 1);
  assert.equal(audit.violations.length, 2);
  // Secret rare floor 250 vs 100 => delta 150; Illustration Rare reverse floor 140*1.25=175 vs 150 => delta 25 * 2 = 50
  assert.equal(audit.totalReclaimPkn, 200);
});

test('planBulkStockEdits builds sequential box·stack·pos locations and percentage price adjustments', () => {
  assert.equal(formatSequentialSlot('BOX-A', 0, { stackSize: 10, startStack: 2, startPosition: 9 }), 'BOX-A·2·9');
  assert.equal(formatSequentialSlot('BOX-A', 2, { stackSize: 10, startStack: 2, startPosition: 9 }), 'BOX-A·3·1');

  const rows = [
    { id: 'l1', pricePkn: 100, condition: 'NM', language: 'EN', location: 'OLD', status: 'active', quantityAvailable: 1 },
    { id: 'l2', pricePkn: 200, condition: 'SP', language: 'IT', location: '', status: 'paused', quantityAvailable: 3 },
  ];
  const plans = planBulkStockEdits(rows, {
    priceMode: 'pct',
    priceValue: -10,
    locationMode: 'set',
    locationBox: 'MEETB',
    sequentialSlots: true,
    stackSize: 50,
    startStack: 1,
    startPosition: 1,
    status: 'active',
  });
  assert.equal(plans.length, 2);
  assert.equal(plans[0].body.pricePkn, 90);
  assert.equal(plans[0].body.location, 'MEETB·1·1');
  assert.equal(plans[1].body.pricePkn, 180);
  assert.equal(plans[1].body.location, 'MEETB·1·2');
  assert.equal(plans[1].body.status, 'active');
});

test('buildExpansionBatchRows filters qty > 0, flags existing stock, and totals batch', () => {
  const cards = [
    { id: 'c1', name: 'Bulbasaur', marketPkn: 40 },
    { id: 'c2', name: 'Charmander', marketPkn: 60 },
    { id: 'c3', name: 'Squirtle', marketPkn: 50 },
  ];
  const res = buildExpansionBatchRows(
    cards,
    { c1: 2, c2: 0, c3: 1 },
    { priceMode: 'market', pctAdjust: -5, location: '151-BOX', sequentialSlots: true, stackSize: 20, startStack: 1, startPosition: 1 },
    new Map([['c1', 4]]),
  );
  assert.equal(res.rows.length, 2);
  assert.equal(res.totalCards, 3);
  assert.equal(res.rows[0].inStockCount, 4);
  assert.equal(res.rows[0].pricePkn, 38);
  assert.equal(res.rows[0].location, '151-BOX·1·1');
  assert.equal(res.rows[1].location, '151-BOX·1·2');
});

test('buildFulfilmentPipeline & buildPickingWave sort wave strictly by Box -> Stack -> Position', () => {
  const sales = [
    { id: 'o1', status: 'paid', buyerName: 'Alice', items: [{ cardId: 'c2', cardName: 'Zard', quantity: 1 }] },
    { id: 'o2', status: 'paid', buyerName: 'Bob', items: [{ cardId: 'c1', cardName: 'Pika', quantity: 2 }] },
    { id: 'o3', status: 'shipped', buyerName: 'Carl', trackingCode: 'TRK1' },
    { id: 'o4', status: 'cancelled', buyerName: 'Dan', items: [{ cardId: 'c3', cardName: 'Mew', pricePkn: 80, quantity: 1 }] },
  ];
  const pipe = buildFulfilmentPipeline(sales, {});
  assert.equal(pipe.to_pick.length, 2);
  assert.equal(pipe.shipped.length, 1);
  assert.equal(pipe.cancelled.length, 1);

  const inv = new Map([
    ['c2', { location: 'boxB·2·5' }],
    ['c1', { location: 'boxA·1·3' }],
  ]);
  const wave = buildPickingWave(pipe.to_pick, inv);
  assert.deepEqual(wave.map((w) => w.cardName), ['Pika', 'Zard']);
  assert.equal(wave[0].boxLabel, 'boxA');

  const rec = extractRecoverableItems(sales, [
    { id: 'p1', cardId: 'c9', cardName: 'Gengar', status: 'paused', pricePkn: 50, quantityAvailable: 1 },
  ]);
  assert.equal(rec.cancelled.length, 1);
  assert.equal(rec.paused.length, 1);
  assert.equal(rec.all.length, 2);
});

test('computeTaxLedger computes Margin Scheme VAT vs Standard VAT and exports CSV', () => {
  const sales = [
    { id: 's1', createdAt: '2026-04-10', status: 'completed', totalEur: 100, feeEur: 5 },
    { id: 's2', createdAt: '2026-04-12', status: 'cancelled', totalEur: 30 },
  ];
  const bought = [{ id: 'b1', createdAt: '2026-03-01', status: 'completed', totalEur: 40 }];
  const expenses = [{ id: 'e1', date: '2026-04-02', vendor: 'LGS', category: 'inventory', amountEur: 20 }];

  const margin = computeTaxLedger({ sales, bought, expenses, year: '2026', scheme: 'margin', vatRatePct: 25 });
  assert.equal(margin.grossRevenue, 100);
  assert.equal(margin.totalCogs, 60);
  assert.equal(margin.grossMargin, 40);
  assert.equal(margin.taxableBase, 40);
  assert.equal(Math.round(margin.estimatedVat), 8); // 40 * 0.25 / 1.25 = 8
  assert.equal(margin.refunds, 30);

  const std = computeTaxLedger({ sales, bought, expenses, year: '2026', scheme: 'standard', vatRatePct: 25 });
  assert.equal(std.taxableBase, 100);
  assert.equal(Math.round(std.estimatedVat), 20); // 100 * 0.25 / 1.25 = 20

  const csv = ledgerToCsv(margin.ledgerRows);
  assert.ok(csv.includes('Date,Type,Reference,Counterparty,Category,Amount_EUR,Fee_EUR'));
  assert.ok(csv.includes('100.00'));
});
