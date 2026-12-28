import assert from 'node:assert/strict';
import test from 'node:test';

import { buildSalesSeries, soldChangeSpan, soldOpeningFacet } from './sold-sales.js';

/** The card desk's usual opening: Near Mint, the printing's own language, no finish. */
const OPENING = { condition: 'NM', language: 'EN', reverse: false, firstEdition: false, graded: false };

test('the opening combination is kept while it still sells', () => {
  const slices = [
    { day: '2026-12-18', condition: 'NM', language: 'EN', reverse: false, medianPkn: 72 },
    { day: '2026-12-20', condition: 'NM', language: 'EN', reverse: true, medianPkn: 90 },
  ];
  assert.equal(soldOpeningFacet(slices, OPENING, '2026-12-28'), null);
  // A flag the graph already snapped on belongs to the opening combination.
  assert.equal(soldOpeningFacet(slices, { ...OPENING, reverse: true }, '2026-12-28'), null);
  // A pick of the visitor's is never moved, recent sales or not.
  assert.equal(soldOpeningFacet(slices, OPENING, '2026-12-28', { picked: true }), null);
});

test('a desk whose usual combination went dead opens on the live one, toggle first', () => {
  const slices = [
    { day: '2026-11-03', condition: 'NM', language: 'EN', reverse: false, medianPkn: 72 },
    { day: '2026-11-06', condition: 'NM', language: 'EN', reverse: false, medianPkn: 66 },
    { day: '2026-11-07', condition: 'NM', language: 'EN', reverse: false, medianPkn: 66 },
    { day: '2026-11-13', condition: 'NM', language: 'EN', reverse: true, medianPkn: 70 },
    { day: '2026-11-15', condition: 'NM', language: 'EN', reverse: true, medianPkn: 74 },
    { day: '2026-12-19', condition: 'NM', language: 'EN', reverse: true, medianPkn: 79 },
    // Two parts away and newer: the single-part change still wins.
    { day: '2026-12-23', condition: 'SP', language: 'EN', reverse: true, medianPkn: 60 },
  ];
  assert.deepEqual(soldOpeningFacet(slices, OPENING, '2026-12-28'), {
    condition: 'NM',
    language: 'EN',
    reverse: true,
    firstEdition: false,
    graded: false,
    day: '2026-12-19',
  });
});

test('the part to change is the earliest of toggle, language, grade, and the newest day breaks a tie', () => {
  // The foil toggle stands first, so it is taken even from an older sale.
  const toggleFirst = [
    { day: '2026-11-05', condition: 'NM', language: 'EN', reverse: false, medianPkn: 66 },
    { day: '2026-12-05', condition: 'NM', language: 'EN', reverse: true, medianPkn: 70 },
    { day: '2026-12-20', condition: 'NM', language: 'DE', reverse: false, medianPkn: 55 },
  ];
  assert.equal(soldOpeningFacet(toggleFirst, OPENING, '2026-12-28').reverse, true);
  assert.equal(soldOpeningFacet(toggleFirst, OPENING, '2026-12-28').language, 'EN');

  // Only another language sold lately: the grade and the toggle stay as they were.
  const otherLanguage = [
    { day: '2026-11-05', condition: 'NM', language: 'EN', reverse: false, medianPkn: 66 },
    { day: '2026-12-10', condition: 'NM', language: 'DE', reverse: false, medianPkn: 55 },
    { day: '2026-12-22', condition: 'NM', language: 'FR', reverse: false, medianPkn: 58 },
  ];
  assert.deepEqual(soldOpeningFacet(otherLanguage, OPENING, '2026-12-28'), {
    condition: 'NM',
    language: 'FR',
    reverse: false,
    firstEdition: false,
    graded: false,
    day: '2026-12-22',
  });

  // The grade stands before the 1st-edition flag in the order of parts to change,
  // even though the 1st-edition sale is the newer of the two.
  const gradeFirst = [
    { day: '2026-12-26', condition: 'NM', language: 'EN', reverse: false, firstEdition: true, medianPkn: 80 },
    { day: '2026-12-01', condition: 'SP', language: 'EN', reverse: false, medianPkn: 40 },
  ];
  assert.deepEqual(soldOpeningFacet(gradeFirst, OPENING, '2026-12-28'), {
    condition: 'SP',
    language: 'EN',
    reverse: false,
    firstEdition: false,
    graded: false,
    day: '2026-12-01',
  });
});

test('of two same-sized changes the one touching the earlier part wins over the newer day', () => {
  // Both sold combinations differ in two parts. The older one moves the toggle,
  // which is the part the desk may move soonest, so it is opened on.
  const twoParts = [
    { day: '2026-12-10', condition: 'NM', language: 'EN', reverse: true, graded: true, medianPkn: 90 },
    { day: '2026-12-20', condition: 'SP', language: 'DE', reverse: false, medianPkn: 55 },
  ];
  assert.deepEqual(soldOpeningFacet(twoParts, OPENING, '2026-12-28'), {
    condition: 'NM',
    language: 'EN',
    reverse: true,
    firstEdition: false,
    graded: true,
    day: '2026-12-10',
  });
});

test('a card nobody sold in the last 30 days keeps its opening combination', () => {
  const slices = [
    { day: '2026-11-27', condition: 'NM', language: 'EN', reverse: false, medianPkn: 66 },
    { day: '2026-11-20', condition: 'NM', language: 'EN', reverse: true, medianPkn: 70 },
    { day: '2026-11-28', condition: 'NM', language: 'DE', reverse: false, medianPkn: 0 },
  ];
  assert.equal(soldOpeningFacet(slices, OPENING, '2026-12-28'), null);
  assert.equal(soldOpeningFacet([], OPENING, '2026-12-28'), null);
});

test('the other printings of an Asian card are not its sold combinations', () => {
  const slices = [
    { day: '2026-11-05', condition: 'NM', language: 'JP', reverse: false, medianPkn: 66 },
    { day: '2026-12-20', condition: 'NM', language: 'EN', reverse: false, medianPkn: 55 },
  ];
  const japanese = { ...OPENING, language: 'JP' };
  assert.equal(soldOpeningFacet(slices, japanese, '2026-12-28', { nationality: 'japanese' }), null);
  // Without that nationality the English sale is the live combination of the same card.
  assert.equal(soldOpeningFacet(slices, japanese, '2026-12-28').language, 'EN');
});

test('the sold change names the two sale days it was measured between', () => {
  const days = [
    { day: '2026-12-01', medianPkn: 72 },
    { day: '2026-12-03', medianPkn: 70 },
    { day: '2026-12-05', medianPkn: 66 },
  ];
  assert.deepEqual(soldChangeSpan(days), {
    pct: -0.083333,
    fromDay: '2026-12-01',
    toDay: '2026-12-05',
    gapDays: 4,
  });
  // One sale day has nothing to compare with, and a shorter span moves the look-back
  // day, not the rule: it is still the newest sale at or before that cutoff.
  assert.equal(soldChangeSpan([days[2]]), null);
  assert.equal(soldChangeSpan([]), null);
  assert.equal(soldChangeSpan(days, 1).fromDay, '2026-12-03');

  const series = buildSalesSeries(days);
  assert.equal(series.change24hPct, -0.083333);
  assert.equal(series.change.toDay, '2026-12-05');
  assert.equal(series.lastDay, '2026-12-05');
});
