import assert from 'node:assert/strict';
import test from 'node:test';

import {
  decodeTradeShare,
  effectiveUnitPkn,
  encodeTradeShare,
  summarizeLiveTrade,
} from './safe-trade.js';

test('effectiveUnitPkn prefers custom tradeValuePkn over live marketPkn', () => {
  assert.equal(effectiveUnitPkn({ tradeValuePkn: 500, marketPkn: 320 }), 500);
  assert.equal(effectiveUnitPkn({ tradeValuePkn: null, marketPkn: 320 }), 320);
  assert.equal(effectiveUnitPkn({ tradeValuePkn: '', marketPkn: 0 }, 240), 240);
  assert.equal(effectiveUnitPkn({}), 0);
});

test('summarizeLiveTrade calculates even trade, trade-in percentage, and cash delta', () => {
  const mySide = [{ quantity: 2, marketPkn: 500 }]; // 1000 PKN
  const theirSide = [{ quantity: 1, marketPkn: 1000 }]; // 1000 PKN

  const even = summarizeLiveTrade(mySide, theirSide, { tradePct: 100 });
  assert.equal(even.myCards, 2);
  assert.equal(even.theirCards, 1);
  assert.equal(even.myPkn, 1000);
  assert.equal(even.theirEffectivePkn, 1000);
  assert.equal(even.deltaPkn, 0);
  assert.equal(even.direction, 'even');

  const tradeIn = summarizeLiveTrade(mySide, theirSide, { tradePct: 80 });
  assert.equal(tradeIn.theirRawPkn, 1000);
  assert.equal(tradeIn.theirEffectivePkn, 800);
  assert.equal(tradeIn.deltaPkn, 200);
  assert.equal(tradeIn.direction, 'they_owe');

  const youOwe = summarizeLiveTrade([{ quantity: 1, marketPkn: 300 }], theirSide, { tradePct: 100 });
  assert.equal(youOwe.deltaPkn, -700);
  assert.equal(youOwe.absDeltaPkn, 700);
  assert.equal(youOwe.direction, 'you_owe');
});

test('encodeTradeShare / decodeTradeShare round-trips two-sided trade snapshot cleanly', () => {
  const encoded = encodeTradeShare({
    tradePct: 85,
    mySide: [{ cardId: '548430', marketplaceGame: 'pokemon', cardName: 'Mime Jr.', setName: 'Paldean Fates', condition: 'NM', language: 'EN', quantity: 2, marketPkn: 120 }],
    theirSide: [{ cardId: '12345', marketplaceGame: 'one_piece', cardName: 'Luffy', setName: 'OP01', condition: 'SP', language: 'JP', quantity: 1, tradeValuePkn: 300 }],
  });
  const decoded = decodeTradeShare(encoded);
  assert.ok(decoded);
  assert.equal(decoded.tradePct, 85);
  assert.equal(decoded.mySide.length, 1);
  assert.equal(decoded.mySide[0].cardName, 'Mime Jr.');
  assert.equal(decoded.mySide[0].quantity, 2);
  assert.equal(decoded.theirSide[0].marketplaceGame, 'one_piece');
  assert.equal(decoded.theirSide[0].tradeValuePkn, 300);
  assert.equal(decodeTradeShare('not-valid-base64!!!'), null);
});
