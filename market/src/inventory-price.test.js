import assert from 'node:assert/strict';
import test from 'node:test';
import { catalogSlugMatchesCard } from './image-urls.js';
import {
  gamePrices, inventoryMarketLabel, inventoryMarketValue, inventoryStrategyValue, marketAmountLabel, priceCheckGroups, priceCheckItem, priceCheckKey, priceGame,
} from './inventory-price.js';

const row = { cardId: '824942' };
const daily = { days: [
  { day: '2026-10-02', lowestAskPkn: 11128, sourceTimestamp: '2026-10-02T02:27:50Z' },
  { day: '2026-09-30', lowestAskPkn: 13128, sourceTimestamp: '2026-09-30T15:57:44Z' },
] };

test('CardTrader price is only the professional seller with the same condition, language and finish', () => {
  const value = inventoryMarketValue({ 824942: { ctMatchedPkn: 14000, ctCheapestPkn: 11128, cardtraderListed: daily } }, row, 'cardtrader');
  assert.equal(value.value, 14000);
  assert.match(value.title, /professional CardTrader seller with the same condition, language and finish/);
  assert.equal(inventoryMarketLabel(value), '14000 PKN');
});

test('no matching professional offer means no CardTrader price, never another facet or a private ask', () => {
  assert.equal(inventoryMarketValue({ 824942: { ctCheapestPkn: 11128, cardtraderListed: daily } }, row, 'cardtrader'), null);
});

test('a reverse or first-edition copy reads its own comp', () => {
  const prices = {
    824942: { ctMatchedPkn: 64 },
    '824942:NM:EN:': { ctMatchedPkn: 64 },
    '824942:NM:EN:R': { ctMatchedPkn: 590 },
  };
  assert.equal(priceCheckKey({ cardId: '824942', condition: 'nm', language: 'en', foilState: 'reverse' }), '824942:NM:EN:R');
  assert.equal(priceCheckKey({ cardId: '837528', condition: 'NM', language: 'EN', foilState: 'reverse', game: 'magic' }), '837528:NM:EN:H');
  assert.equal(priceCheckKey({ card_id: '824942', condition: 'NM', language: 'EN', first_edition: true }), '824942:NM:EN:F');
  assert.equal(priceCheckKey({ cardId: '1', condition: 'LP', language: 'IT' }), '1:SP:IT:');
  assert.equal(priceCheckKey({ cardId: '1', condition: 'HP', language: 'IT' }), '1:PL:IT:');
  assert.equal(priceCheckKey({ cardId: '1', condition: 'PO', language: 'IT' }), '1:Poor:IT:');
  assert.equal(inventoryMarketValue(prices, { cardId: '824942', condition: 'NM', language: 'EN', reverse: true }, 'cardtrader').value, 590);
  assert.equal(inventoryMarketValue(prices, { cardId: '824942', condition: 'NM', language: 'EN' }, 'cardtrader').value, 64);
});

test('graded, signed, altered and foil copies carry their own flags in the server order', () => {
  assert.equal(priceCheckKey({ cardId: '1', condition: 'NM', language: 'EN', graded: true }), '1:NM:EN:G');
  assert.equal(priceCheckKey({ cardId: '1', condition: 'NM', language: 'EN', signed: true, altered: true }), '1:NM:EN:SA');
  assert.equal(priceCheckKey({ cardId: '1', condition: 'NM', language: 'EN', foil_state: 'foil' }), '1:NM:EN:H');
  assert.equal(priceCheckKey({
    cardId: '1', condition: 'NM', language: 'EN', reverse: true, firstEdition: true, foil: true, graded: true, signed: true, altered: true,
  }), '1:NM:EN:RFHGSA');
  // An item keys like the row it came from (fetchPriceCheck sends items).
  const item = priceCheckItem({ card_id: '7', condition: 'LP', language: 'it', foilState: 'reverse', graded: true });
  assert.equal(priceCheckKey(item), '7:SP:IT:RG');
  // A graded copy never reads the raw copy's comp.
  const prices = { 7: { ctMatchedPkn: 50 }, '7:NM:EN:': { ctMatchedPkn: 50 }, '7:NM:EN:G': { ctMatchedPkn: null } };
  assert.equal(inventoryMarketValue(prices, { cardId: '7', condition: 'NM', language: 'EN', graded: true }, 'cardtrader'), null);
});

test('rows price against their own game', () => {
  assert.equal(priceGame({ marketplaceGame: 'riftbound' }), 'riftbound');
  assert.equal(priceGame({ marketplace_game: 'magic' }, 'pokemon'), 'magic');
  assert.equal(priceGame({}, 'one_piece'), 'one_piece');
  assert.equal(priceGame({ marketplaceGame: '' }), 'pokemon');
});

test('price checks group rows by their own game, the desk game for rows without one', () => {
  const rows = [
    { cardId: '824942', condition: 'NM', language: 'EN' },
    { cardId: '801148', condition: 'LP', language: 'EN', marketplaceGame: 'riftbound' },
    { card_id: '5001', condition: 'NM', language: 'IT', marketplace_game: 'magic', foil: true },
    { cardId: '801149', condition: 'NM', language: 'EN', marketplaceGame: 'riftbound' },
    { cardId: 'sealed-box', marketplaceGame: 'riftbound' },
  ];
  const groups = priceCheckGroups(rows, 'pokemon');
  assert.deepEqual(groups.map((group) => [group.game, group.items.map(priceCheckKey)]), [
    ['pokemon', ['824942:NM:EN:']],
    ['riftbound', ['801148:SP:EN:', '801149:NM:EN:']],
    ['magic', ['5001:NM:IT:H']],
  ]);
  // On the Riftbound desk, a row without a game is a Riftbound card.
  assert.deepEqual(priceCheckGroups([{ cardId: '1' }], 'riftbound').map((group) => group.game), ['riftbound']);
  assert.deepEqual(priceCheckGroups([], 'pokemon'), []);
  assert.deepEqual(priceCheckGroups([{ cardId: '' }, { cardId: 'abc' }], 'pokemon'), []);
});

test('price checks hold at most 100 priceable rows across games', () => {
  const rows = [{ cardId: 'x' }, ...Array.from({ length: 150 }, (_, index) => ({
    cardId: String(index + 1), marketplaceGame: index % 2 ? 'riftbound' : 'pokemon',
  }))];
  const groups = priceCheckGroups(rows, 'pokemon');
  assert.equal(groups.reduce((sum, group) => sum + group.items.length, 0), 100);
  assert.equal(groups.at(-1).items.at(-1).cardId, '100');
  assert.equal(priceCheckGroups(rows, 'pokemon', { limit: 3 }).flatMap((group) => group.items).length, 3);
});

test('a row reads the comp of its own game, never a colliding card id of another game', () => {
  const byGame = {
    pokemon: { '801148:NM:EN:': { ctMatchedPkn: 900 } },
    riftbound: { '801148:NM:EN:': { ctMatchedPkn: 240, ctBasis: 'zero' } },
    magic: null,
  };
  const rift = { cardId: '801148', condition: 'NM', language: 'EN', marketplaceGame: 'riftbound' };
  assert.equal(inventoryMarketValue(gamePrices(byGame, rift, 'pokemon'), rift, 'cardtrader').value, 240);
  const poke = { cardId: '801148', condition: 'NM', language: 'EN' };
  assert.equal(inventoryMarketValue(gamePrices(byGame, poke, 'pokemon'), poke, 'cardtrader').value, 900);
  assert.equal(inventoryMarketValue(gamePrices(byGame, poke, 'riftbound'), poke, 'cardtrader').value, 240);
  // A game whose check failed, or was never asked, has no comp.
  assert.deepEqual(gamePrices(byGame, { cardId: '1', marketplaceGame: 'magic' }, 'pokemon'), {});
  assert.deepEqual(gamePrices(byGame, { cardId: '1', marketplaceGame: 'one_piece' }, 'pokemon'), {});
  assert.deepEqual(gamePrices(undefined, poke, 'pokemon'), {});
});

test('other games read the CardTrader Zero price file', () => {
  const value = inventoryMarketValue({ 801148: { ctMatchedPkn: 240, ctBasis: 'zero' } }, { cardId: '801148' }, 'cardtrader');
  assert.equal(value.value, 240);
  assert.match(value.title, /CardTrader Zero seller with the same language and finish, in this condition or better/);
  assert.doesNotMatch(value.title, /Prices of/);
});

test('the CardTrader column is net of the seller fee and names the ask', () => {
  const value = inventoryMarketValue({ 801148: { ctMatchedPkn: 219.5, ctMatchedGrossPkn: 240, ctBasis: 'zero', ctFee: { pct: 7, vatPct: 22, minCents: 1, channel: 'zero' } } }, { cardId: '801148' }, 'cardtrader');
  assert.equal(value.value, 219.5);
  assert.match(value.title, /Net of CardTrader's 7% seller fee \+ 22% VAT \(ask 240 PKN\)\./);
  assert.equal(value.askPkn, 240, 'the ask shows under the net in the cell, in the cell currency');
  const plain = inventoryMarketValue({ 1: { ctMatchedPkn: 26 } }, { cardId: '1' }, 'cardtrader');
  assert.equal(plain.askPkn, null);
});

test('a market comp prints in the currency the seller reads prices in', () => {
  const value = inventoryMarketValue({ 801148: { ctMatchedPkn: 63, ctMatchedGrossPkn: 66 } }, { cardId: '801148' }, 'cardtrader');
  assert.equal(value.value, 63, 'the row itself keeps the PKN the sort and the server read');
  assert.equal(value.askPkn, 66);
  assert.equal(inventoryMarketLabel(value, 'DKK'), '2.4 DKK');
  assert.equal(marketAmountLabel(value.askPkn, 'DKK'), '2.48 DKK');
  assert.equal(inventoryMarketLabel(value, 'EUR'), '€0.32');
  assert.equal(inventoryMarketLabel(value), '63 PKN', 'no currency asked: the stored unit');
  assert.equal(inventoryMarketLabel(value, 'PKN'), '63 PKN');
  assert.equal(marketAmountLabel(66, 'pkn'), '66 PKN');
  assert.equal(marketAmountLabel(value.askPkn, 'PKN'), '66 PKN');
  assert.equal(inventoryMarketLabel(value, 'GBP'), '63 PKN', 'a code with no rate keeps the stored unit');
  assert.equal(marketAmountLabel(null, 'DKK'), '');
});

test('a price from the price store says when the store was refilled', () => {
  const value = inventoryMarketValue({ 801148: { ctMatchedPkn: 240, ctBasis: 'zero', ctAsOf: '2026-10-21T04:31:07Z' } }, { cardId: '801148' }, 'cardtrader');
  assert.equal(value.value, 240);
  assert.match(value.title, /Prices of 2026-10-21 04:31 UTC\.$/);
  const junk = inventoryMarketValue({ 801148: { ctMatchedPkn: 240, ctBasis: 'pro', ctAsOf: '<b>' } }, { cardId: '801148' }, 'cardtrader');
  assert.doesNotMatch(junk.title, /Prices of/);
});

test('TCGplayer variants retain USD and source timestamps without PKN conversion', () => {
  const value = inventoryMarketValue({ 824942: { tcgplayer: [
    { marketPrice: '59.2700', subtype: 'Holofoil', sourceTimestamp: '2026-09-30T20:05:12Z' },
    { marketPrice: '70.10', subtype: 'Reverse Holofoil', sourceTimestamp: '2026-09-30T20:05:12Z' },
  ] } }, row, 'tcgplayer');
  assert.equal(value.currency, 'USD');
  assert.equal(inventoryMarketLabel(value), '$59.27–$70.10 USD');
  assert.match(value.title, /Holofoil: \$59.2700/);
  assert.match(value.title, /condition is unspecified/);
});

test('missing, null, zero and invalid TCGplayer quotes stay unavailable', () => {
  assert.equal(inventoryMarketValue({ 824942: { tcgplayer: [
    { marketPrice: null }, { marketPrice: '0' }, { marketPrice: '-1' }, { marketPrice: 'unknown' },
  ] } }, row, 'tcgplayer'), null);
  assert.equal(inventoryMarketValue({}, row, 'cardtrader'), null);
  assert.equal(inventoryMarketLabel(null), '—');
});

const scanned = { sources: { cardmarketoffers: {
  asOf: '2026-11-10',
  pro: {
    '': { pkn: 40, eur: 0.2, offers: 9, countsComplete: true, condition: 'SP', language: 'EN', finish: '*', firstEdition: '*' },
    CLFE: { pkn: 60, eur: 0.3, offers: 3, countsComplete: true, condition: 'NM', language: 'IT', finish: 'N', firstEdition: 'N' },
  },
  private: { CLFE: { pkn: 20, eur: 0.1, offers: 1, countsComplete: true, condition: 'NM', language: 'IT', finish: 'N', firstEdition: 'N' } },
} } };
const ita = { cardId: '824942', condition: 'NM', language: 'IT' };

test('the two Cardmarket chips read the professional and the private offer separately', () => {
  const pro = inventoryMarketValue({ 824942: scanned }, ita, 'cardmarketpro');
  assert.equal(pro.value, 60);
  assert.equal(inventoryMarketLabel(pro), '60 PKN');
  assert.match(pro.title, /Cheapest professional or powerseller Cardmarket offer with this card's condition, language, finish and 1st edition, as listed\./);
  assert.match(pro.title, /3 offers seen\./);
  assert.match(pro.title, /The other kind of seller asks 20 PKN\./);
  assert.match(pro.title, /Scanned 2026-11-10; kept 31 days\.$/);
  const priv = inventoryMarketValue({ 824942: scanned }, ita, 'cardmarketprivate');
  assert.equal(priv.value, 20);
  assert.match(priv.title, /Cheapest private Cardmarket offer/);
  assert.match(priv.title, /1 offer seen\./);
  assert.match(priv.title, /The other kind of seller asks 60 PKN\./);
});

test('a one-of-a-kind copy reads only the cheapest offer scanned, never the exact-copy key', () => {
  const anyOnly = { sources: { cardmarketoffers: { asOf: '2026-11-10', pro: { '': { pkn: 40, offers: 9 } } } } };
  const exactOnly = { sources: { cardmarketoffers: { pro: { CLFE: { pkn: 60 } } } } };
  for (const flag of [{ graded: true }, { signed: true }, { altered: true }]) {
    const value = inventoryMarketValue({ 824942: anyOnly }, { ...ita, ...flag }, 'cardmarketpro');
    assert.equal(value.value, 40);
    assert.match(value.title, /any copy/);
    assert.doesNotMatch(value.title, /1st edition/);
    assert.doesNotMatch(value.title, /The other kind of seller/);
    assert.equal(inventoryMarketValue({ 824942: exactOnly }, { ...ita, ...flag }, 'cardmarketpro'), null);
  }
  assert.equal(inventoryMarketValue({ 824942: exactOnly }, ita, 'cardmarketpro').value, 60);
});

test('an unscanned card, seller type or facet has no Cardmarket price at all', () => {
  // The scan asked `*` for the finish, so no facet agrees on all four yet.
  const star = { sources: { cardmarketoffers: { asOf: '2026-11-10', pro: { '': { pkn: 40 } } } } };
  assert.equal(inventoryMarketValue({ 824942: star }, ita, 'cardmarketpro'), null);
  assert.equal(inventoryMarketValue({ 824942: scanned }, ita, 'cardmarketprivate').value, 20);
  assert.equal(inventoryMarketValue({ 824942: { sources: { cardmarketoffers: { pro: { CLFE: { pkn: 60 } } } } } }, ita, 'cardmarketprivate'), null);
  assert.equal(inventoryMarketValue({ 824942: { ctMatchedPkn: 500 } }, ita, 'cardmarketpro'), null);
  assert.equal(inventoryMarketValue({ 824942: { sources: { cardmarketoffers: { pro: { CLFE: { pkn: 0 } } } } } }, ita, 'cardmarketpro'), null);
  assert.equal(inventoryMarketValue({}, ita, 'cardmarketpro'), null);
});

test('a scan that stopped short says the price is an upper bound', () => {
  const short = { sources: { cardmarketoffers: {
    pro: { CLFE: { pkn: 60, offers: 2, countsComplete: false } },
  } } };
  const value = inventoryMarketValue({ 824942: short }, ita, 'cardmarketpro');
  assert.equal(value.value, 60);
  assert.match(value.title, /The scan stopped before the last page, so this is an upper bound\./);
  assert.doesNotMatch(value.title, /Scanned/);
  assert.doesNotMatch(inventoryMarketValue({ 824942: scanned }, ita, 'cardmarketpro').title, /upper bound/);
});

test('Pokoin sold fallback is explicitly attributed to CardTrader inferred sales', () => {
  const value = inventoryMarketValue({ 824942: { soldMedianPkn: 20000 } }, row, 'pokoin');
  assert.equal(value.value, 20000);
  assert.match(value.title, /CardTrader 30-day inferred-sale median/);
  assert.equal(inventoryMarketLabel(value), '20000 PKN');
});

test('CardTrader thin-book outlier flags asks >= 2.5x above Cardmarket guide trend', () => {
  const beldum = { cardId: '219862', condition: 'NM', language: 'IT' };
  const val = inventoryMarketValue({
    '219862:NM:IT:': {
      ctMatchedPkn: 666,
      ctMatchedGrossPkn: 700,
      ctMatch: { CLFE: { pkn: 666, grossPkn: 700, offers: 3 } },
      sources: { cardmarket: { trend: { '': { pkn: 40, eur: 0.2 } } } },
    },
  }, beldum, 'cardtrader');
  assert.equal(val.offers, 3);
  assert.deepEqual(val.outlier, { ratio: 17.5, refLabel: 'CM', refPkn: 40 });
  assert.match(val.title, /17\.5× above Cardmarket guide trend/);

  const dhelmise = { cardId: '798874', condition: 'NM', language: 'EN' };
  const liquid = inventoryMarketValue({
    '798874:NM:EN:': {
      ctMatchedPkn: 437,
      ctMatchedGrossPkn: 460,
      ctMatch: { CLFE: { pkn: 437, grossPkn: 460, offers: 26 } },
      sources: { cardmarket: { trend: { '': { pkn: 462, eur: 2.31 } } } },
    },
  }, dhelmise, 'cardtrader');
  assert.equal(liquid.offers, 26);
  assert.equal(liquid.outlier, null);
});

test('CardTrader outlier check prefers facet-matched Cardmarket offers over flat guide trend', () => {
  // Snorlax Skyridge EN SP: CT ask €115 (23000 PKN) vs CM EN SP €58 (11600 PKN) = 1.98x (NOT an outlier),
  // even though flat CM guide trend €30.36 (6072 PKN) would falsely flag 3.8x.
  const snorlax = { cardId: '255520', condition: 'SP', language: 'EN' };
  const matched = inventoryMarketValue({
    '255520:SP:EN:': {
      ctMatchedPkn: 21036,
      ctMatchedGrossPkn: 23000,
      ctMatch: { CLFE: { pkn: 21036, grossPkn: 23000, offers: 2 } },
      sources: {
        cardmarket: { trend: { '': { pkn: 6072, eur: 30.36 } } },
        cardmarketoffers: {
          asOf: '2026-12-19',
          pro: { CLFE: { pkn: 12000, eur: 60, offers: 8 }, '': { pkn: 4994, eur: 24.97 } },
          private: { CLFE: { pkn: 11600, eur: 58, offers: 14 }, '': { pkn: 4900, eur: 24.5 } },
        },
      },
    },
  }, snorlax, 'cardtrader');
  assert.equal(matched.outlier, null);

  // When CT ask IS >= 2.5x above the facet-matched CM offer floor, flag against the matched floor (not minimum/guide).
  const overpriced = inventoryMarketValue({
    '255520:SP:EN:': {
      ctMatchedPkn: 31000,
      ctMatchedGrossPkn: 34800,
      ctMatch: { CLFE: { pkn: 31000, grossPkn: 34800, offers: 1 } },
      sources: {
        cardmarket: { trend: { '': { pkn: 6072, eur: 30.36 } } },
        cardmarketoffers: {
          asOf: '2026-12-19',
          pro: { CLFE: { pkn: 12000, eur: 60, offers: 8 } },
          private: { CLFE: { pkn: 11600, eur: 58, offers: 14 } },
        },
      },
    },
  }, snorlax, 'cardtrader');
  assert.deepEqual(overpriced.outlier, { ratio: 3, refLabel: 'CM', refPkn: 11600 });
  assert.match(overpriced.title, /3× above Cardmarket offers/);

  // Steps down to CLF / CL / C when CLFE is absent, before falling back to guide trend.
  const partialFacet = inventoryMarketValue({
    '255520:SP:EN:': {
      ctMatchedPkn: 21036,
      ctMatchedGrossPkn: 23000,
      ctMatch: { CLFE: { pkn: 21036, grossPkn: 23000, offers: 2 } },
      sources: {
        cardmarket: { trend: { '': { pkn: 6072, eur: 30.36 } } },
        cardmarketoffers: {
          asOf: '2026-12-19',
          private: { CL: { pkn: 11600, eur: 58, offers: 5 } },
        },
      },
    },
  }, snorlax, 'cardtrader');
  assert.equal(partialFacet.outlier, null);
});

test('CardTrader Zero pro and Zero normal stay strictly separate', () => {
  const zeraora = { cardId: '261054', condition: 'NM', language: 'IT' };
  const book = {
    '261054:NM:IT:': {
      ctMatchedPkn: 400,
      ctMatchedGrossPkn: 436,
      ctMatch: { CLFE: { pkn: 400, grossPkn: 436, offers: 3 } },
      ctMatchZeroAll: { CLFE: { pkn: 346, grossPkn: 378, offers: 5 } },
      ctMatchZero: { CLFE: { pkn: 399, grossPkn: 436, offers: 2 } },
      ctMatchZeroNormal: { CLFE: { pkn: 346, grossPkn: 378, offers: 3 } },
      sources: { cardmarket: { trend: { '': { pkn: 256, eur: 1.28 } } } },
    },
  };
  const allZero = inventoryMarketValue(book, zeraora, 'cardtraderzeroall');
  assert.equal(allZero.value, 346);
  assert.equal(allZero.askPkn, 378);
  assert.equal(allZero.offers, 5);
  assert.equal(allZero.offersLabel, 'Zero');

  const proZero = inventoryMarketValue(book, zeraora, 'cardtraderzeropro');
  assert.equal(proZero.value, 399);
  assert.equal(proZero.askPkn, 436);
  assert.equal(proZero.offers, 2);
  assert.equal(proZero.offersLabel, 'pro');

  const normalZero = inventoryMarketValue(book, zeraora, 'cardtraderzeronormal');
  assert.equal(normalZero.value, 346);
  assert.equal(normalZero.askPkn, 378);
  assert.equal(normalZero.offers, 3);
  assert.equal(normalZero.offersLabel, 'normal');

  // No normal Zero offer returns null rather than falling back to pro Zero.
  const proOnly = { '261054:NM:IT:': { ctMatchZero: { CLFE: { pkn: 399, grossPkn: 436, offers: 2 } } } };
  assert.equal(inventoryMarketValue(proOnly, zeraora, 'cardtraderzeronormal'), null);
});

test('priceGame resolves per-card TCG from game, catalog, imageUrl, and defaultsSnapshot', () => {
  assert.equal(priceGame({ game: 'one_piece' }, 'riftbound'), 'one_piece');
  assert.equal(priceGame({ recognition: { catalog: 'onepiece-en' } }, 'pokemon'), 'one_piece');
  assert.equal(priceGame({ recognition: { catalog: 'mtg-en' } }, 'pokemon'), 'magic');
  assert.equal(priceGame({ imageUrl: '/card-images/riftbound/400553_card.jpg' }, 'pokemon'), 'riftbound');
  assert.equal(priceGame({ defaultsSnapshot: { game: 'pokemon' } }, 'riftbound'), 'pokemon');
  assert.equal(priceGame({ cardId: '716646' }, 'riftbound'), 'riftbound');
});

test('catalogSlugMatchesCard matches Farfetchd without hyphen mismatch', () => {
  assert.equal(
    catalogSlugMatchesCard(
      '/card-images/12345_farfetchd-55-144.jpg',
      { id: '24690', name: "Farfetch'd", number: '55/144' },
    ),
    true,
  );
  assert.equal(
    catalogSlugMatchesCard(
      '/card-images/12345_pikachu-v-union.jpg',
      { id: '24690', name: "Farfetch'd", number: '55/144' },
    ),
    false,
  );
});

test('inventoryStrategyValue evaluates a personal strategy against row price checks', () => {
  const row = { cardId: '261054', condition: 'NM', language: 'IT' };
  const book = {
    '261054:NM:IT:': {
      ctMatchZeroAll: { CLFE: { pkn: 400, grossPkn: 430, offers: 5 } },
      ctMatchZero: { CLFE: { pkn: 450, grossPkn: 485, offers: 2 } },
    },
  };
  const undercutZero = {
    id: 'strat-1',
    name: 'Undercut Zero 5%',
    source: 'cardtrader',
    basis: 'offers',
    zeroOnly: true,
    zeroSeller: 'all',
    action: 'undercut',
    amountPct: 5,
    amountPkn: 0,
    rounding: 'none',
    minPkn: 10,
    feeExclusive: true,
    match: { condition: true, language: true, foil: true, firstEdition: true },
  };
  const val = inventoryStrategyValue(book, row, undercutZero);
  assert.equal(val.currency, 'PKN');
  assert.equal(val.value, 380);
  assert.equal(val.askPkn, 400);
  assert.equal(val.askPrefix, 'base');
  assert.match(val.title, /Undercut Zero 5%/);

  const exactMatch = { ...undercutZero, action: 'match', amountPct: 0 };
  const matched = inventoryStrategyValue(book, row, exactMatch);
  assert.equal(matched.value, 400);
  assert.equal(matched.askPkn, null);

  assert.equal(inventoryStrategyValue({}, row, undercutZero), null);
  assert.equal(inventoryStrategyValue(book, row, null), null);
});
