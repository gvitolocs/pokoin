import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { test } from 'node:test';
import { authGreeting, countryFlag, countryName, GREETED_COUNTRIES } from './auth-greeting.js';

const EU = 'AT BE BG HR CY CZ DK EE FI FR DE GR HU IE IT LV LT LU MT NL PL PT RO SK SI ES SE'.split(' ');

test('every EU country and every other listed one is greeted', () => {
  for (const country of [...EU, ...GREETED_COUNTRIES]) {
    const hello = authGreeting({ country });
    assert.ok(hello.text && hello.lang, country);
  }
});

test('every flag is a file that ships or a drawing', () => {
  for (const country of GREETED_COUNTRIES) {
    const flag = countryFlag(country);
    if (!flag || flag.startsWith('data:image/svg+xml,')) continue;
    assert.ok(existsSync(new URL(`../public${flag}`, import.meta.url)), `${country}: ${flag}`);
  }
});

test('the country wins, then the browser, then English', () => {
  assert.equal(authGreeting({ country: 'DK', language: 'en-GB' }).text, 'Hej!');
  assert.equal(authGreeting({ country: 'it' }).text, 'Ciao!');
  assert.equal(authGreeting({ country: '', language: 'pt-BR' }).text, 'Olá!');
  assert.equal(authGreeting({ country: 'ZZ', language: 'nb-NO' }).text, 'Hei!');
  assert.equal(authGreeting({ language: 'xx' }).text, 'Hi!');
  assert.equal(authGreeting().lang, 'en');
});

test('Traditional Chinese has its own flag', () => {
  assert.equal(authGreeting({ language: 'zh-Hant-HK' }).flag, '/flags/zht.svg');
  assert.equal(authGreeting({ language: 'zh-CN' }).flag, '/flags/zh.svg');
});

test('country names are words, and nonsense has none', () => {
  assert.equal(countryName('dk'), 'Denmark');
  assert.equal(countryName(''), '');
  assert.equal(countryName('D1'), '');
  assert.equal(countryFlag('ZZ'), '');
});
