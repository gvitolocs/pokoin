import assert from 'node:assert/strict';
import { test } from 'node:test';
import { BASKET_MAX, basketLines, basketTotalPkn, copiesBought, lineState } from './tool-basket.js';

const A = '6f1c2d3e-4b5a-4c6d-8e9f-0a1b2c3d4e5f';
const B = '9b8a7c6d-5e4f-4a3b-9c8d-7e6f5a4b3c2d';
const C = '12345678-1234-4abc-8def-1234567890ab';

const offer = (over = {}) => ({ status: 'active', quantityAvailable: 5, pricePkn: 900, ...over });

test('a basket fragment becomes lines in the order it was written', () => {
  const { lines, unread } = basketLines(`#${A}x2,${B}x10`);
  assert.deepEqual(lines, [{ id: A, copies: 2 }, { id: B, copies: 10 }]);
  assert.equal(unread, 0);
});

test('copies are part of the line, so a bare id is not read', () => {
  const { lines, unread } = basketLines(`#${A}`);
  assert.deepEqual(lines, []);
  assert.equal(unread, 1);
});

test('wrong counts and shapes of ids are left out and counted', () => {
  const bad = ['x2', `${A}x0`, `${A}x100`, `${A}x1.5`, `${A}x`, `${A}xx1`, `${A}xA`, 'not-a-uuid-x2', `${A}x-1`];
  for (const hash of bad) {
    const { lines, unread } = basketLines(hash);
    assert.equal(lines.length, 0, hash);
    assert.ok(unread >= 1, hash);
  }
  // A bare id among good lines is dropped on its own.
  assert.deepEqual(basketLines(`${A}x1,${B}`), { lines: [{ id: A, copies: 1 }], unread: 1, onCardPage: 0 });
});

test('a card sold on its card page is counted apart, never read as a line', () => {
  const live = 'cardtrader:live:481203';
  const { lines, unread, onCardPage } = basketLines(`#${live}x2,${A}x1,${live}x3,CARDTRADER:LIVE:77`);
  assert.deepEqual(lines, [{ id: A, copies: 1 }]);
  assert.equal(onCardPage, 2);
  assert.equal(unread, 0);
});

test('a card page id without digits, or with them in the wrong place, is not one', () => {
  for (const hash of ['cardtrader:live:x2', 'cardtrader:live:', 'cardtrader:live:12ax2', 'cardtrader:123', 'live:123']) {
    assert.deepEqual(basketLines(hash), { lines: [], unread: 1, onCardPage: 0 }, hash);
  }
});

test('an id written in capitals is the same listing, and repeats are one line', () => {
  const { lines, unread } = basketLines(`#${A.toUpperCase()}x3,${A}x4,${A}x99`);
  assert.deepEqual(lines, [{ id: A, copies: 99 }]);
  assert.equal(unread, 0);
});

test('copies of one listing add up but stay within what the cart can hold', () => {
  const { lines } = basketLines(`#${A}x60,${A}x60`);
  assert.deepEqual(lines, [{ id: A, copies: 99 }]);
});

test('a basket longer than fifty lines keeps its first fifty and says about the rest', () => {
  const { lines, unread } = basketLines(Array.from({ length: 62 }, (_, i) => {
    const hex = (n) => n.toString(16).padStart(2, '0');
    return `${hex(i)}234567-1234-4abc-8def-1234567890abx1`;
  }).join(','));
  assert.equal(lines.length, BASKET_MAX);
  assert.equal(unread, 12);
});

test('no fragment is no basket, not a line that could not be read', () => {
  for (const hash of [undefined, '', '#', '#,', '#  ,  ']) assert.deepEqual(basketLines(hash), { lines: [], unread: 0, onCardPage: 0 }, String(hash));
});

test('a line is gone, short or whole', () => {
  assert.equal(lineState(null, 1), 'gone');
  assert.equal(lineState(offer({ status: 'sold' }), 1), 'gone');
  assert.equal(lineState(offer({ quantityAvailable: 0 }), 3), 'gone');
  assert.equal(lineState(offer({ quantityAvailable: 2 }), 3), 'few');
  assert.equal(lineState(offer({ quantityAvailable: 3 }), 3), 'ok');
  assert.equal(lineState(offer(), 1), 'ok');
  // A listing that carries no count cannot be promised either.
  assert.equal(lineState({ pricePkn: 900 }, 1), 'gone');
});

test('the cart takes at most what the seller has, and nothing of a gone line', () => {
  assert.equal(copiesBought(null, 4), 0);
  assert.equal(copiesBought(offer({ quantityAvailable: 2 }), 4), 2);
  assert.equal(copiesBought(offer({ quantityAvailable: 9 }), 4), 4);
});

test('the total is what would really be bought', () => {
  assert.equal(basketTotalPkn([]), 0);
  assert.equal(basketTotalPkn(null), 0);
  assert.equal(basketTotalPkn([{ offer: offer({ pricePkn: 900 }), copies: 2 }, { offer: offer({ pricePkn: 1500 }), copies: 1 }]), 3300);
  // A short line is priced at the copies the cart would take, a gone line is not priced at all.
  assert.equal(basketTotalPkn([{ offer: offer({ pricePkn: 900, quantityAvailable: 1 }), copies: 3 }, { offer: offer({ status: 'sold' }), copies: 2 }]), 900);
  assert.equal(basketTotalPkn([{ offer: { pricePkn: 'not a price' }, copies: 2 }]), 0);
});
