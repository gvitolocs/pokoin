import assert from 'node:assert/strict';
import { test } from 'node:test';
import { deviceSignInUrl } from './device-sign-in.js';
import { encodeQr } from './qr.js';
import { qrArtSvg } from './qr-art.js';

const qr = encodeQr(deviceSignInUrl('Ab3_-Ab3_-Ab3_-Ab3_-Ab'), { ecc: 'H' });
const art = qrArtSvg(qr, 'url(#p)');

test('the sign-in address fits a code of 41 dots a side', () => {
  assert.equal(qr.size, 41);
});

test('every dark dot is drawn once, except the corners and the middle, in a handful of shapes', () => {
  const want = new Set();
  const corner = (x, y) => (x < 7 && y < 7) || (x > 33 && y < 7) || (x < 7 && y > 33);
  qr.modules.forEach((row, y) => row.forEach((on, x) => {
    if (on && !corner(x, y) && !(x > 15 && x < 25 && y > 15 && y < 25)) want.add(`${x},${y}`);
  }));
  const drawn = [...art.matchAll(/M([\d.]+) (-?[\d.]+)h\.24/g)].map(([, x, y]) => `${Math.round(x - 0.38)},${Math.round(Number(y) + 0.02)}`);
  assert.equal(drawn.length, want.size);
  assert.deepEqual(new Set(drawn), want);
  assert.ok(art.match(/<path/g).length <= 9);
});

test('the three corners are square rings around a square, painted like the rest', () => {
  for (const [x, y] of [[0, 0], [34, 0], [0, 34]]) {
    assert.ok(art.includes(`M${x} ${y}h7v7h-7zM${x + 1} ${y + 1}h5v5h-5zM${x + 2} ${y + 2}h3v3h-3z`), `${x},${y}`);
  }
  assert.ok(!/fill="(?!url\(#p\))/.test(art));
});
