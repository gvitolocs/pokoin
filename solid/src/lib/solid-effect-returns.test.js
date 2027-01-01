import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { parse } from '@babel/parser';

// Solid 2 calls what an effect's second function returns as its cleanup. A number or a string there throws, and then nothing
// on the page updates any more (docs/SOLID2.md). `() => count++` is enough.
const ROOT = fileURLToPath(new URL('..', import.meta.url));
const EFFECTS = new Set(['createEffect', 'createRenderEffect', 'onSettled']);
/** Calls that hand back their own undo. */
const GIVES_UNDO = /^(?:subscribe|watch|bind|listen|on|keep|when|warm)[A-Z]/;

function sources(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return sources(path);
    return /\.jsx?$/.test(entry.name) && !entry.name.endsWith('.test.js') ? [path] : [];
  });
}

/** The effects in `code` whose second function returns something that is not a cleanup, as `line: text`. */
export function badReturns(code) {
  const bad = [];
  const visit = (node) => {
    if (!node || typeof node !== 'object') return;
    if (Array.isArray(node)) {
      node.forEach(visit);
      return;
    }
    if (node.type === 'CallExpression' && EFFECTS.has(node.callee.name)) {
      const apply = node.arguments[node.callee.name === 'onSettled' ? 0 : 1];
      const body = apply?.type === 'ArrowFunctionExpression' ? apply.body : null;
      const undo = body && (body.type === 'BlockStatement' || body.type === 'ArrowFunctionExpression'
        || (body.type === 'CallExpression' && GIVES_UNDO.test(body.callee.name || body.callee.property?.name || '')));
      if (apply?.async || (body && !undo)) bad.push(`${apply.loc.start.line}: ${code.slice(apply.start, apply.end).slice(0, 80)}`);
    }
    for (const key in node) if (key !== 'loc') visit(node[key]);
  };
  visit(parse(code, { sourceType: 'module', plugins: ['jsx'] }).program);
  return bad;
}

test('the check sees the mistakes and lets the right forms through', () => {
  for (const code of [
    'createEffect(() => a(), () => count++);',
    'createEffect(a, (v) => setB(v));',
    'createRenderEffect(a, (v) => (el.title = v));',
    'onSettled(async () => { await load(); });',
  ]) assert.equal(badReturns(code).length, 1, code);
  for (const code of [
    'createEffect(() => a(), (v) => { count += v; });',
    'createEffect(a, () => () => stop());',
    'onSettled(() => subscribeTheme(paint));',
    'onSettled(() => { const t = setInterval(x, 1); return () => clearInterval(t); });',
  ]) assert.deepEqual(badReturns(code), [], code);
});

test('no effect of the site returns something that is not a cleanup', () => {
  const found = sources(ROOT).flatMap((path) => {
    const code = readFileSync(path, 'utf8');
    return /create(?:Render)?Effect|onSettled/.test(code) ? badReturns(code).map((line) => `${relative(ROOT, path)}:${line}`) : [];
  });
  assert.deepEqual(found, []);
});
