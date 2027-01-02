import assert from 'node:assert/strict';
import test from 'node:test';
import {
  applyLastMedianPrices,
  countryFromLocale,
  currencyForCountry,
  currencyFromLocale,
  DKK_PER_EUR,
  eurCentsFromPkn,
  fiatFromPkn,
  formatEurAndDkkFromPkn,
  formatFiatCentsFromPkn,
  formatFiatFromPkn,
  formatLocalFromEurCents,
  formatLocalFromPkn,
  formatPkn,
  formatPknNumber,
  idsMissingTilePrice,
  lastMedianFromSales,
  lastMedianMapFromBatch,
  LIST_CURRENCIES,
  listingPriceToPkn,
  listPriceHint,
  moneyFromPkn,
  pknFromEur,
  pknRateLabel,
  tilePricePkn,
} from './pkn.js';

test('PKN prices are digits only so a comma cannot look like a decimal', () => {
  assert.equal(formatPkn(2642), '2642 PKN');
  assert.equal(formatPkn(22126), '22126 PKN');
  assert.equal(formatPknNumber(2642), '2642');
  assert.equal(formatPkn(12.5), '12.5 PKN');
  assert.equal(formatPkn(0), '');
  assert.doesNotMatch(formatPkn(2642), /,/);
});

test('buyer currency follows country; DK shows DKK converted from PKN', () => {
  assert.equal(currencyForCountry('DK'), 'DKK');
  assert.equal(currencyForCountry('IT'), 'EUR');
  assert.equal(currencyForCountry('US'), 'USD');
  assert.equal(countryFromLocale('da-DK'), 'DK');
  assert.equal(countryFromLocale('en-US'), 'US');
  assert.equal(currencyFromLocale('da-DK'), 'DKK');
  assert.equal(currencyFromLocale('en-US'), 'USD');
  assert.equal(formatFiatFromPkn(20, 'DKK'), '0.75 DKK');
  assert.equal(formatFiatFromPkn(20, 'EUR'), '€0.1');
  // 21 PKN is 10.5 euro-cents → Stripe rounds to 11 cents → 83 øre, not the raw 0.79 float.
  assert.equal(formatFiatFromPkn(21, 'DKK'), '0.83 DKK');
  assert.equal(formatLocalFromPkn(20, 'DKK'), '0.75 DKK (20 PKN)');
  assert.equal(formatLocalFromEurCents(650, 'DKK'), '48.75 DKK');
  assert.equal(formatEurAndDkkFromPkn(20), '0.75 DKK (20 PKN)');
});

test('a price that is about to be paid prints its cents', () => {
  assert.equal(formatFiatCentsFromPkn(900, 'USD'), '$4.50');
  assert.equal(formatFiatCentsFromPkn(900, 'EUR'), '€4.50');
  assert.equal(formatFiatCentsFromPkn(40, 'DKK'), '1.50 DKK');
  // A buyer with no currency of their own is priced in euros, like every other label here.
  assert.equal(formatFiatCentsFromPkn(20, 'PKN'), '€0.10');
  assert.equal(formatFiatCentsFromPkn(0, 'USD'), '');
});

test('EUR and USDT asks use 1 PKN = 0.005', () => {
  assert.equal(pknFromEur(62.29), 12458);
  assert.equal(listingPriceToPkn(1, 'USD'), 200);
  assert.equal(listingPriceToPkn(1, 'EUR'), 200);
  assert.equal(listingPriceToPkn(DKK_PER_EUR, 'DKK'), 200);
  assert.equal(listingPriceToPkn(489235, 'PKN'), 489235);
  assert.deepEqual(LIST_CURRENCIES, ['PKN', 'EUR', 'USD', 'DKK']);
});

test('list form hint converts the PKN suggestion into the selected currency', () => {
  assert.equal(listPriceHint(12458, 'EUR'), '62.29');
  assert.equal(listPriceHint(200, 'USD'), '1');
  assert.equal(listPriceHint(200, 'DKK'), '7.5');
  assert.equal(listPriceHint(489235, 'PKN'), '489235');
  assert.equal(fiatFromPkn(200, 'EUR'), 1);
});

test('EUR placeholder round-trips the PKN suggestion', () => {
  const pkn = 12458;
  const hint = listPriceHint(pkn, 'EUR');
  assert.equal(hint, '62.29');
  assert.equal(listingPriceToPkn(hint, 'EUR'), pkn);
  assert.equal(listingPriceToPkn('489,235', 'PKN'), 489235);
});

test('last-day sold median fills version tiles that have no catalog price', () => {
  assert.deepEqual(
    lastMedianMapFromBatch({
      prices: [
        { card_id: '600692', median_pkn: 982 },
        { card_id: '612610', median_pkn: 0 },
        { card_id: 'nope', median_pkn: 12 },
      ],
    }),
    { 600692: 982 },
  );
  assert.equal(lastMedianFromSales({ series: { lastMedianPkn: 982 } }), 982);
  assert.equal(lastMedianFromSales({ series: { lastMedianPkn: null } }), null);
  const rows = applyLastMedianPrices(
    [{ id: '600692', name: 'Castform Sunny Form' }, { id: '612610', name: 'Castform Sunny Form' }],
    { 600692: 982 },
  );
  assert.equal(tilePricePkn(rows[0]), 982);
  assert.equal(tilePricePkn(rows[1]), null);
  assert.deepEqual(
    idsMissingTilePrice(rows),
    ['612610'],
  );
  assert.equal(eurCentsFromPkn(64000), 32000);
  assert.equal(moneyFromPkn(64000, 'EUR').amount, '320.00');
  assert.equal(moneyFromPkn(64000, 'DKK').amount, '2400.00');
  assert.equal(moneyFromPkn(64000, 'DKK').eurCents, 32000);
});

test('pknRateLabel names the rate in the currency the price is shown in', () => {
  assert.equal(pknRateLabel('EUR'), '1 PKN = €0.005');
  assert.equal(pknRateLabel('USD'), '1 PKN = $0.005');
  assert.equal(pknRateLabel('DKK'), '1 PKN = 0.0375 DKK');
});
