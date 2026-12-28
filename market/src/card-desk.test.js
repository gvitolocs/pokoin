import assert from 'node:assert/strict';
import test from 'node:test';

import { SOLD_PRICE_FRESH_DAYS, soldMarketNote } from './card-desk.js';

const TODAY = '2026-12-28';
/** The page's own day style, said the way the graph's hover says it. */
const dayMonth = (day) => `${day.slice(8, 10)}/${day.slice(5, 7)}`;
const CHANGE = { pct: -0.083333, fromDay: '2026-12-22', toDay: '2026-12-25', gapDays: 3 };

/** The note for a card whose price is from `saleDay`, with the usual change. */
const noteFor = (saleDay, change = CHANGE) => soldMarketNote({
  saleDay,
  change,
  today: TODAY,
  formatDate: dayMonth,
});

test('a recent sale keeps the change and says which sale it is measured against', () => {
  const note = noteFor('2026-12-25');
  assert.equal(note.empty, false);
  assert.equal(note.stale, false);
  assert.equal(note.text, '-8.3% vs the sale 3 days earlier');
  assert.match(note.title, /not over the last 3 days/);
  // A rise carries its sign, and the days told are the distance between the two
  // sales, not the confirmation span the change was looked back over.
  assert.equal(noteFor('2026-12-26', { ...CHANGE, pct: 0.1, gapDays: 9 }).text, '+10.0% vs the sale 9 days earlier');
});

test('an old sale says it is sold, and on which day', () => {
  const eight = noteFor('2026-12-20');
  // A bare date under "Market price" does not say what it dates.
  assert.equal(eight.text, 'sold 20/12');
  assert.equal(eight.day, '20/12');
  assert.equal(eight.stale, true);
  assert.equal(eight.empty, true);
  assert.match(eight.title, /Last sold 20\/12/);
  assert.equal(noteFor('2026-10-29').text, 'sold 29/10');
  // The week itself is still this week's price.
  assert.equal(SOLD_PRICE_FRESH_DAYS, 7);
  assert.equal(noteFor('2026-12-21').stale, false);
  assert.equal(noteFor('2026-12-20').stale, true);
});

test('a card with one sale, or with none, has nothing to compare', () => {
  const once = noteFor('2026-12-26', null);
  assert.equal(once.text, '—');
  assert.equal(once.empty, true);
  assert.equal(once.stale, false);
  assert.match(once.title, /No earlier sold day/);

  const none = soldMarketNote({ saleDay: '', change: null, today: TODAY, formatDate: dayMonth });
  assert.equal(none.text, '—');
  assert.equal(none.empty, true);
  assert.match(none.title, /No sold price yet/);
  assert.equal(soldMarketNote({}).text, '—');
});
