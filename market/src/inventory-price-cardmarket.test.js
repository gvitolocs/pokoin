import assert from 'node:assert/strict';
import test from 'node:test';

import { inventoryMarketLabel, inventoryMarketValue, priceCheckKey } from './inventory-price.js';

/** An ungraded English near-mint copy, the row every case here reads. */
const row = { cardId: '12345', condition: 'NM', language: 'EN' };

const CM_SOURCES = ['cardmarket', 'cardmarketoffers', 'cardmarketpro', 'cardmarketprivate'];

/** `prices` as the inventory board holds it: one entry under the row's key. */
function prices(entry) {
  return { [priceCheckKey(row)]: entry };
}

test('a cardmarket chip with no cardmarket number shows nothing', () => {
  // The answer carries Pokoin's cheapest ask and the sold median, but no
  // Cardmarket of its own: the chip is empty, never another market's number.
  const held = prices({ pokoinCheapestPkn: 90, soldMedianPkn: 80, ctMatchedPkn: 70 });
  for (const source of CM_SOURCES) {
    assert.equal(inventoryMarketValue(held, row, source), null, source);
    assert.equal(inventoryMarketLabel(inventoryMarketValue(held, row, source), 'EUR'), '—', source);
  }
  // No entry at all is the same answer.
  for (const source of CM_SOURCES) assert.equal(inventoryMarketValue({}, row, source), null, source);
});

test('the price guide answers only the guide chip', () => {
  const held = prices({
    pokoinCheapestPkn: 90,
    sources: { cardmarket: { asOf: '2026-12-01', trend: { '': { pkn: 120, eur: 1.2 }, F: { pkn: 300, eur: 3 } } } },
  });
  const guide = inventoryMarketValue(held, row, 'cardmarket');
  assert.equal(guide.value, 120);
  assert.equal(guide.currency, 'PKN');
  assert.match(guide.title, /Cardmarket price guide trend for this card at €1\.20\. Guide of 2026-12-01\./);
  // A chip of scanned offers has no scan to read, and Pokoin keeps its own ask.
  for (const source of ['cardmarketoffers', 'cardmarketpro', 'cardmarketprivate']) {
    assert.equal(inventoryMarketValue(held, row, source), null, source);
  }
  assert.equal(inventoryMarketValue(held, row, 'pokoin').value, 90);
});

test('the scanned offers answer the seller chips, and the cheapest seller wins', () => {
  const held = prices({
    pokoinCheapestPkn: 90,
    sources: {
      cardmarketoffers: {
        asOf: '2026-12-10T08:00:00Z',
        pro: { CLFE: { pkn: 200, offers: 3 }, '': { pkn: 180, offers: 5 } },
        private: { CLFE: { pkn: 150, offers: 2 } },
      },
    },
  });
  assert.equal(inventoryMarketValue(held, row, 'cardmarketpro').value, 200);
  assert.equal(inventoryMarketValue(held, row, 'cardmarketprivate').value, 150);
  const cheapest = inventoryMarketValue(held, row, 'cardmarketoffers');
  assert.equal(cheapest.value, 150);
  assert.match(cheapest.title, /5 offers seen\./);
  assert.match(cheapest.title, /Scanned 2026-12-10; kept 31 days\./);
  // The guide chip has no guide row here, and a card no scan reached is empty.
  assert.equal(inventoryMarketValue(held, row, 'cardmarket'), null);
  assert.equal(inventoryMarketValue(prices({ sources: { cardmarketoffers: {} } }), row, 'cardmarketoffers'), null);
});

test('each seller chip keeps its own kind of seller', () => {
  const pro = prices({ sources: { cardmarketoffers: { pro: { CLFE: { pkn: 200, offers: 1 } } } } });
  const privateSeller = prices({ sources: { cardmarketoffers: { private: { CLFE: { pkn: 150, offers: 1 } } } } });
  assert.equal(inventoryMarketValue(pro, row, 'cardmarketpro').value, 200);
  assert.equal(inventoryMarketValue(pro, row, 'cardmarketprivate'), null);
  assert.equal(inventoryMarketValue(privateSeller, row, 'cardmarketprivate').value, 150);
  assert.equal(inventoryMarketValue(privateSeller, row, 'cardmarketpro'), null);
  assert.equal(inventoryMarketValue(privateSeller, row, 'cardmarketoffers').value, 150);
  // A number that is not a number is no number: a zero ask stays empty.
  assert.equal(inventoryMarketValue(prices({ sources: { cardmarketoffers: { pro: { CLFE: { pkn: 0 } } } } }), row, 'cardmarketpro'), null);
});
