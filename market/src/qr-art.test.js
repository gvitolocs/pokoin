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

test('every dark dot is drawn once, except the corners and the middle', () => {
  let dark = 0;
  let middle = 0;
  const corner = (x, y) => (x < 7 && y < 7) || (x > 33 && y < 7) || (x < 7 && y > 33);
  qr.modules.forEach((row, y) => row.forEach((on, x) => {
    if (!on || corner(x, y)) return;
    if (x > 15 && x < 25 && y > 15 && y < 25) middle += 1;
    else dark += 1;
  }));
  assert.ok(middle > 0);
  assert.equal(art.match(/rx="\.4"/g).length, dark);
});

test('the three corners are square and painted like the rest', () => {
  const corners = art.match(/<rect[^>]+width="6"[^>]+>/g);
  assert.equal(corners.length, 3);
  assert.ok(corners.every((rect) => !rect.includes('rx=')));
  assert.ok(!/fill="(?!none|url\(#p\))/.test(art));
});
