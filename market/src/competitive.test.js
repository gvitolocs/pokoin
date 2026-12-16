import test from 'node:test';
import assert from 'node:assert/strict';
import {
  FLAG,
  FORMAT,
  SET_ICON,
  SPRITE,
  buildCompetitiveUrl,
  cardDestinationHref,
  money,
  parseFeaturedResult,
  placeSuffix,
  placeTierClass,
  shareTierClass,
  scanUrl,
} from './competitive.js';

test('competitive asset helpers stay strictly same-origin Pokoin CDN', () => {
  assert.equal(SPRITE('Dragapult'), '/card-images/competitive/sprites/dragapult.png');
  assert.equal(FORMAT('standard'), '/card-images/competitive/formats/standard.png');
  assert.equal(FLAG('US'), '/card-images/competitive/flags/us.svg');
  assert.equal(SET_ICON('twm'), '/card-images/competitive/sets/TWM.png');
  assert.equal(scanUrl('twm', '130'), '/card-images/competitive/scans/TWM_130_R_EN.png');
  assert.equal(scanUrl('PRE', '4'), '/card-images/competitive/scans/PRE_004_R_EN.png');
  assert.equal(scanUrl('', '1'), '');
  for (const out of [SPRITE('pikachu'), FORMAT('standard-jp'), FLAG('jp'), SET_ICON('DLR'), scanUrl('DLR', '1')]) {
    assert.ok(out.startsWith('/card-images/competitive/'));
    assert.ok(!out.includes('limitlesstcg'));
  }
});

test('buildCompetitiveUrl serializes filters and skips empty fields', () => {
  assert.equal(buildCompetitiveUrl({ view: 'overview' }), '/api/marketplace-competitive?view=overview');
  assert.equal(
    buildCompetitiveUrl({ view: 'tournaments', tab: 'completed', regions: ['EU', 'NA'], q: '', page: 2 }),
    '/api/marketplace-competitive?view=tournaments&tab=completed&regions=EU%2CNA&page=2',
  );
  assert.equal(buildCompetitiveUrl({ deckId: '284' }), '/api/marketplace-competitive?deckId=284');
});

test('formatting and card destination helpers', () => {
  assert.equal(placeSuffix(1), 'st');
  assert.equal(placeSuffix(2), 'nd');
  assert.equal(placeSuffix(3), 'rd');
  assert.equal(placeSuffix(11), 'th');
  assert.equal(placeSuffix(21), 'st');
  assert.equal(money(85000), '$85,000');
  assert.equal(
    cardDestinationHref({ marketplacePath: '/marketplace/en/cards/1234', cardId: 'twm-130', name: 'Dragapult ex' }),
    '/marketplace/en/cards/1234',
  );
  assert.equal(
    cardDestinationHref({ cardId: 'twm-130', name: 'Dragapult ex' }),
    '/marketplace/competitive/cards/twm-130',
  );
});

test('share tier, placement medal, and featured result helpers', () => {
  assert.equal(shareTierClass(33.02), 'comp-share-t5');
  assert.equal(shareTierClass(11.83), 'comp-share-t4');
  assert.equal(shareTierClass(7.41), 'comp-share-t3');
  assert.equal(shareTierClass(2.44), 'comp-share-t2');
  assert.equal(shareTierClass(0.8), 'comp-share-t1');

  assert.equal(placeTierClass(1), 'comp-place-gold');
  assert.equal(placeTierClass(2), 'comp-place-silver');
  assert.equal(placeTierClass(3), 'comp-place-bronze');
  assert.equal(placeTierClass(9), 'comp-place-other');

  const parsed = parseFeaturedResult({
    line: '2nd Place Regional Stuttgart - Ye Wang Chen',
    list: '29519',
    flag: 'DE',
  });
  assert.deepEqual(parsed, {
    place: 2,
    placeLabel: '2nd',
    event: 'Regional Stuttgart',
    player: 'Ye Wang Chen',
    flag: 'DE',
    list: '29519',
  });
});
