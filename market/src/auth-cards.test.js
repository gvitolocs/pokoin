import assert from 'node:assert/strict';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import { AUTH_CARDS, cardPicture } from './auth-cards.js';
import { GAMES } from './game.js';

test('every card has a picture and a back that ship', () => {
  assert.equal(AUTH_CARDS.length, 8);
  for (const { face, back, name } of AUTH_CARDS) {
    for (const file of [face, back]) {
      assert.ok(existsSync(new URL(`../public/signin/${file}.webp`, import.meta.url)), `${name}: ${file}`);
    }
  }
  assert.match(cardPicture('c0'), /signin\/c0\.webp$/);
});

test('a card links to its page under its own game', () => {
  const slugs = Object.values(GAMES).map((game) => game.slug).filter(Boolean);
  const games = AUTH_CARDS.map(({ to }) => to.match(/^(?:\/([a-z-]+))?\/marketplace\/en\/cards\/\d+\/[a-z0-9-]+$/));
  assert.ok(games.every(Boolean));
  const prefixed = games.map((match) => match[1]).filter((slug) => slug && slug !== 'marketplace');
  assert.ok(prefixed.every((slug) => slugs.includes(slug)), prefixed.join());
  assert.equal(prefixed.length, 6);
  assert.equal(new Set(prefixed).size, 6);
});

test('the pages never name a public file by a bare address, which only works on a developer machine', () => {
  const dir = new URL('../../solid/src/components/auth/', import.meta.url);
  const files = [
    ...readdirSync(dir).filter((name) => name.endsWith('.jsx')).map((name) => new URL(name, dir)),
    new URL('../../solid/src/pages/Auth.jsx', import.meta.url),
    new URL('../../solid/src/pages/AppSignIn.jsx', import.meta.url),
  ];
  for (const file of files) {
    assert.doesNotMatch(readFileSync(file, 'utf8'), /["'`(]\/(?:signin|games|brand|flags)\//, file.pathname);
  }
});
