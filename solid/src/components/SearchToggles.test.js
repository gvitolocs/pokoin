import assert from 'node:assert/strict';
import fs from 'node:fs';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const searchTogglesPath = path.resolve(path.dirname(fileURLToPath(import.meta.url)), 'SearchToggles.jsx');
const searchBoxCssPath = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../../market/src/search-box.css');

test('GameStrip keeps uncontrolled navigation, aria-current, and global menu trigger unchanged', () => {
  const src = fs.readFileSync(searchTogglesPath, 'utf8');
  const start = src.indexOf('export function GameStrip(');
  const end = src.indexOf('export function GameSelect(');
  assert.ok(start >= 0 && end > start, 'GameStrip source section found');
  const body = src.slice(start, end);

  assert.match(body, /const controlled = \(\) => typeof props\.onSelect === 'function';/);
  assert.match(body, /const activeId = \(\) => \(props\.value !== undefined \? props\.value : game\(\)\.id\);/);
  assert.match(body, /aria-current=\{!controlled\(\) && isCurrent\(\) \? 'true' : undefined\}/);
  assert.match(body, /aria-pressed=\{controlled\(\) \? String\(isCurrent\(\)\) : undefined\}/);
  assert.match(body, /controlled\(\) \? props\.onSelect\(item\.id\) : changeGame\(item\.id\)/);
  assert.match(body, /typeof props\.onAll === 'function' \? props\.onAll\(\) : setMenuCalls\(\(calls\) => calls \+ 1\)/);
  assert.match(body, /aria-label=\{props\.ariaLabel \|\| 'Change game'\}/);

  const css = fs.readFileSync(searchBoxCssPath, 'utf8');
  assert.match(css, /\.game-strip\s*\{\s*display:\s*none;\s*\}/);
});
