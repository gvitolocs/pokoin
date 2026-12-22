import fs from 'node:fs';
import path from 'node:path';
import assert from 'node:assert/strict';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const srcDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

function walk(dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...walk(full));
    else if (/\.(?:js|jsx|ts|tsx)$/.test(entry.name) && !entry.name.includes('.test.')) out.push(full);
  }
  return out;
}

/**
 * Count top-level comma-separated arguments inside a `createEffect(...)` call,
 * ignoring strings, template literals, comments, and nested parens/brackets.
 */
function findSingleArgCreateEffects(source) {
  const violations = [];
  const re = /\bcreateEffect\s*\(/g;
  let match;
  while ((match = re.exec(source)) !== null) {
    let i = match.index + match[0].length;
    let depth = 1;
    let inStr = null;
    let esc = false;
    let commas = 0;
    while (i < source.length && depth > 0) {
      const ch = source[i];
      if (inStr) {
        if (esc) esc = false;
        else if (ch === '\\') esc = true;
        else if (ch === inStr) inStr = null;
      } else if (ch === '"' || ch === "'" || ch === '`') {
        inStr = ch;
      } else if (ch === '/' && source[i + 1] === '/') {
        const nl = source.indexOf('\n', i);
        if (nl === -1) break;
        i = nl;
      } else if (ch === '/' && source[i + 1] === '*') {
        const end = source.indexOf('*/', i + 2);
        if (end === -1) break;
        i = end + 1;
      } else if (ch === '(' || ch === '[' || ch === '{') {
        depth += 1;
      } else if (ch === ')' || ch === ']' || ch === '}') {
        depth -= 1;
      } else if (ch === ',' && depth === 1) {
        commas += 1;
      }
      i += 1;
    }
    if (commas === 0) {
      const line = source.slice(0, match.index).split('\n').length;
      violations.push(line);
    }
  }
  return violations;
}

test('every createEffect call in solid/src uses Solid 2.0 two-argument (compute, effect) form', () => {
  const bad = [];
  for (const file of walk(srcDir)) {
    const src = fs.readFileSync(file, 'utf8');
    const lines = findSingleArgCreateEffects(src);
    for (const line of lines) {
      bad.push(`${path.relative(srcDir, file)}:${line}`);
    }
  }
  assert.deepEqual(
    bad,
    [],
    `Found Solid 1.x single-argument createEffect() call(s) that crash Solid 2.0 at runtime: ${bad.join(', ')}`,
  );
});
