import assert from 'node:assert/strict';
import test from 'node:test';
import { suggestMetaParts, suggestNameLines } from '../../../market/src/identity.js';
import { flattenPickable } from './live-suggest-rows.js';

const STUB = (printing) => printing.__stub === true;

function group(overrides = {}) {
  return {
    name: 'Cynthia',
    localized_name: 'Camilla',
    printings: [
      { card_id: '270625', name: 'Cynthia', set_name: 'Ultra Prism', collector_number: '119/156' },
    ],
    ...overrides,
  };
}

test('flattenPickable keeps the English name and carries the search-language one', () => {
  const rows = flattenPickable([group()], null, 'pokemon', () => 'thumb.webp');
  assert.equal(rows.length, 1);
  assert.equal(rows[0].name, 'Cynthia');
  assert.equal(rows[0].localizedName, 'Camilla');
  assert.deepEqual(rows[0], {
    id: '270625',
    name: 'Cynthia',
    localizedName: 'Camilla',
    set: 'Ultra Prism',
    number: '119/156',
    image: 'thumb.webp',
    symbolUrl: '',
    nationality: '',
    expansion_nationality: '',
    game: 'pokemon',
  });
});

test('flattenPickable prefers a printing’s own localized name', () => {
  const rows = flattenPickable([group({
    printings: [{ card_id: '1', name: 'Cynthia', localized_name: 'Cintia' }],
  })], null, 'pokemon');
  assert.equal(rows[0].localizedName, 'Cintia');
});

test('flattenPickable leaves the localized name empty when it repeats English', () => {
  const rows = flattenPickable([group({ localized_name: 'cynthia' })], null, 'pokemon');
  assert.equal(rows[0].name, 'Cynthia');
  assert.equal(rows[0].localizedName, '');
});

test('flattenPickable still drops a live stub and a printing without an id', () => {
  const rows = flattenPickable([group({
    printings: [
      { card_id: '1', name: 'Cynthia' },
      { card_id: '2', name: 'Ultra Beast', __stub: true },
      { name: 'No Id' },
    ],
  })], STUB, 'pokemon');
  assert.deepEqual(rows.map((row) => row.id), ['1']);
});

test('flattenPickable keeps every row field a satellite game has', () => {
  const rows = flattenPickable([group({
    localized_name: '',
    printings: [{ id: 'mtg-1', name: 'Veteran Swordsmith', set: 'Magic 2010', number: '039' }],
  })], null, 'mtg');
  assert.equal(rows[0].game, 'mtg');
  assert.equal(rows[0].localizedName, '');
  assert.equal(rows[0].number, '039');
});

test('suggestNameLines puts the search-language name on top', () => {
  assert.deepEqual(suggestNameLines({ name: 'Cynthia', localizedName: 'Camilla' }), {
    title: 'Camilla',
    sub: 'Cynthia',
  });
});

test('suggestNameLines gives one line when there is nothing to translate', () => {
  assert.deepEqual(suggestNameLines({ name: 'Cynthia', localizedName: 'Cynthia' }), {
    title: 'Cynthia',
    sub: '',
  });
  assert.deepEqual(suggestNameLines({ name: 'Cynthia' }), { title: 'Cynthia', sub: '' });
});

test('suggestMetaParts splits the line at the collector number it holds', () => {
  assert.deepEqual(suggestMetaParts({ set: 'Ultra Prism', number: '119/156' }, ' '), {
    before: 'Ultra Prism ',
    number: '119/156',
    after: '',
  });
  assert.deepEqual(
    suggestMetaParts({ setName: 'Scarlet Violet 151', number: 'SV82/SV94' }, ' · '),
    { before: 'Scarlet Violet 151 · ', number: 'SV82/SV94', after: '' },
  );
  assert.deepEqual(suggestMetaParts({ set: 'Paldea', number: '119a/156' }, ' ').number, '119a/156');
});

test('suggestMetaParts leaves the rarity words in front of the number muted', () => {
  assert.deepEqual(suggestMetaParts({ set: 'Paldea', number: 'Special Illustration Rare | 184/132' }, ' '), {
    before: 'Paldea Special Illustration Rare | ',
    number: '184/132',
    after: '',
  });
});

test('suggestMetaParts lights a number out of a line the identity clips badly', () => {
  assert.deepEqual(
    suggestMetaParts({ set: 'Ultra Prism Promos', number: 'STAFF | Regional Championships 119/156' }, ' '),
    { before: 'Ultra Prism Promos STAFF | Regional Championships ', number: '119/156', after: '' },
  );
});

test('suggestMetaParts falls back to a last collector word when the clipped number is none', () => {
  assert.deepEqual(suggestMetaParts({ set: 'Darkrai', number: 'Foil Promo 214' }, ' '), {
    before: 'Darkrai Foil Promo ',
    number: '214',
    after: '',
  });
  assert.deepEqual(suggestMetaParts({ set: 'Iono\'s Nasty Birthday', number: 'PROMO 214' }, ' ').number, 'PROMO 214');
});

test('suggestMetaParts leaves a line without a collector number whole and unlit', () => {
  assert.deepEqual(suggestMetaParts({ set: 'Ultra Prism', number: '' }, ' '), {
    before: 'Ultra Prism',
    number: '',
    after: '',
  });
  assert.deepEqual(suggestMetaParts({ set: 'Ultra Prism', number: 'STAFF | Regional Championships' }, ' '), {
    before: 'Ultra Prism STAFF | Regional Championships',
    number: '',
    after: '',
  });
});

test('suggestMetaParts never reorders or changes the line it splits', () => {
  const rows = [
    { set: 'Ultra Prism', number: '119/156' },
    { set: 'Ultra Prism Promos', number: 'STAFF | Regional Championships 119/156' },
    { set: 'Scarlet & Violet', number: 'SV82/SV94' },
    { set: '', number: '270625' },
    { set: 'Iono\'s Nasty Birthday', number: '' },
  ];
  for (const row of rows) {
    const parts = suggestMetaParts(row, ' ');
    const joined = `${parts.before}${parts.number}${parts.after}`;
    assert.equal(joined, [row.set, row.number].filter(Boolean).join(' '));
    assert.ok(!parts.after || parts.number);
  }
});
