import test from 'node:test';
import assert from 'node:assert/strict';
import { GAMES } from './game.js';
import { GAME_THEMES, gameTheme, gameThemeStyle } from './game-themes.js';

const HEX_RE = /^#[0-9a-f]{6}$/i;

test('every game in GAMES has a distinct valid brand theme in GAME_THEMES', () => {
  const games = Object.values(GAMES);
  assert.ok(games.length >= 54);
  const accents = new Set();
  for (const g of games) {
    const theme = GAME_THEMES[g.id];
    assert.ok(theme, `missing GAME_THEMES entry for ${g.id}`);
    assert.match(theme.accent, HEX_RE, `invalid accent hex for ${g.id}`);
    assert.match(theme.bgA, HEX_RE, `invalid bgA hex for ${g.id}`);
    assert.match(theme.bgB, HEX_RE, `invalid bgB hex for ${g.id}`);
    assert.equal(gameTheme(g), theme);
    const style = gameThemeStyle(g.id);
    assert.equal(style['--tcg-accent'], theme.accent);
    accents.add(theme.accent.toLowerCase());
  }
  assert.ok(accents.size >= 45, `expected rich color variety across 54 games, got ${accents.size} unique accents`);
});
