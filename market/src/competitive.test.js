import test from 'node:test';
import assert from 'node:assert/strict';
import {
  FLAG,
  FORMAT,
  SET_ICON,
  SPRITE,
  buildCompetitiveUrl,
  cardDestinationHref,
  cleanFormatLabel,
  isCodeOnlyCardName,
  isLimitlessSourceUrl,
  isRealCollectorNumber,
  limitlessGameUrl,
  limitlessUrl,
  money,
  newestDecklist,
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

test('Limitless source address picks valid addresses and game fallbacks', () => {
  assert.equal(limitlessGameUrl('pokemon'), 'https://limitlesstcg.com');
  assert.equal(limitlessGameUrl('one_piece'), 'https://onepiece.limitlesstcg.com');
  assert.equal(limitlessGameUrl('digimon'), 'https://play.limitlesstcg.com');
  assert.equal(limitlessGameUrl(''), 'https://play.limitlesstcg.com');

  assert.equal(
    limitlessUrl('https://limitlesstcg.com/tournaments/123', 'one_piece'),
    'https://limitlesstcg.com/tournaments/123',
  );
  assert.equal(
    limitlessUrl('https://www.limitlesstcg.com/decks/1', 'digimon'),
    'https://www.limitlesstcg.com/decks/1',
  );

  // Foreign hosts, plain http, and lookalike domains are refused.
  assert.equal(limitlessUrl('https://example.com/tournaments/1', 'pokemon'), 'https://limitlesstcg.com');
  assert.equal(limitlessUrl('https://limitlesstcg.com.evil.example/x', 'pokemon'), 'https://limitlesstcg.com');
  assert.equal(limitlessUrl('https://notlimitlesstcg.com/x', 'pokemon'), 'https://limitlesstcg.com');
  assert.equal(limitlessUrl('http://limitlesstcg.com/x', 'one_piece'), 'https://onepiece.limitlesstcg.com');
  assert.equal(limitlessUrl('javascript:alert(1)', 'digimon'), 'https://play.limitlesstcg.com');
  assert.equal(isLimitlessSourceUrl('https://play.limitlesstcg.com/tournament/abc'), true);
  assert.equal(isLimitlessSourceUrl('https://example.com'), false);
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

test('cleanFormatLabel drops the Select Options placeholder', () => {
  assert.equal(cleanFormatLabel('One Piece (Select Options)'), 'One Piece');
  assert.equal(cleanFormatLabel('Standard (Select Options)'), 'Standard');
  assert.equal(cleanFormatLabel('Select Options'), '');
  assert.equal(cleanFormatLabel('  select options  '), '');
  // A real label is left untouched, including a parenthetical that is not the placeholder.
  assert.equal(cleanFormatLabel('Standard (JP)'), 'Standard (JP)');
  assert.equal(cleanFormatLabel('Expanded'), 'Expanded');
  assert.equal(cleanFormatLabel(''), '');
  assert.equal(cleanFormatLabel(null), '');
  assert.equal(cleanFormatLabel(undefined), '');
});

test('isCodeOnlyCardName flags bare card codes, not human names', () => {
  assert.equal(isCodeOnlyCardName('EB04-058'), true);
  assert.equal(isCodeOnlyCardName('OP18-058'), true);
  assert.equal(isCodeOnlyCardName('SVI-199'), true);
  // Equals `${set}-${num}` verbatim.
  assert.equal(isCodeOnlyCardName('EB04-058', 'EB04', '058'), true);
  // Human names never look like a code.
  assert.equal(isCodeOnlyCardName('Monkey D. Luffy'), false);
  assert.equal(isCodeOnlyCardName('Pikachu'), false);
  assert.equal(isCodeOnlyCardName('Blastoise ex'), false);
  assert.equal(isCodeOnlyCardName(''), false);
  assert.equal(isCodeOnlyCardName(null), false);
});

test('isRealCollectorNumber skips words, never a real number', () => {
  for (const num of ['058', '12/100', 'L-058', 'TG05', 'RC24', 'SV107', 'L', '']) {
    assert.equal(isRealCollectorNumber(num), true, num);
  }
  for (const word of ['THE', 'ONE']) assert.equal(isRealCollectorNumber(word), false, word);
});

test('newestDecklist picks the most recent result that has a list', () => {
  const results = [
    { list: 'A', hasList: true, iso: '2024-01-05' },
    { list: 'B', hasList: true, iso: '2024-03-20' },
    { list: 'C', hasList: true, iso: '2024-02-10' },
  ];
  assert.equal(newestDecklist(results).list, 'B');

  // Results without a real list are ignored even when newer.
  const mixed = [
    { list: 'X', hasList: false, iso: '2024-12-31' },
    { list: 'Y', hasList: true, iso: '2024-06-01' },
    { hasList: true, iso: '2024-11-11' },
  ];
  assert.equal(newestDecklist(mixed).list, 'Y');

  // No dates: keep the first result that has a list.
  const undated = [
    { list: 'first', hasList: false },
    { list: 'second', hasList: true },
    { list: 'third', hasList: true },
  ];
  assert.equal(newestDecklist(undated).list, 'second');

  assert.equal(newestDecklist([]), null);
  assert.equal(newestDecklist([{ list: 'Z', hasList: false }]), null);
});
