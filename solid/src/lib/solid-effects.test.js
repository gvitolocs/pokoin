import fs from 'node:fs';
import path from 'node:path';
import assert from 'node:assert/strict';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { parse } from '@babel/parser';

const srcDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

function walk(dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...walk(full));
    else if (/\.jsx$/.test(entry.name) && !entry.name.includes('.test.')) out.push(full);
  }
  return out;
}

function visit(node, fn) {
  if (!node || typeof node !== 'object') return;
  if (Array.isArray(node)) {
    for (const child of node) visit(child, fn);
    return;
  }
  if (!node.type) return;
  fn(node);
  for (const [k, v] of Object.entries(node)) {
    if (k === 'loc' || k === 'start' || k === 'end' || k === 'leadingComments' || k === 'trailingComments' || k === 'innerComments') continue;
    visit(v, fn);
  }
}

function findCleanupCalls(node, found = []) {
  visit(node, (n) => {
    if (n.type === 'CallExpression' && n.callee?.type === 'Identifier' && n.callee.name === 'onCleanup') {
      found.push(n.loc?.start?.line || 0);
    }
  });
  return found;
}

function hasNonCleanupReturn(fnNode) {
  if (!fnNode?.body) return false;
  if (fnNode.type === 'ArrowFunctionExpression' && fnNode.body.type !== 'BlockStatement') {
    return true;
  }
  return false;
}

function scanSource(source, relPath) {
  const ast = parse(source, { sourceType: 'module', plugins: ['jsx'] });
  const issues = [];
  visit(ast, (node) => {
    if (node.type !== 'CallExpression' || node.callee?.type !== 'Identifier') return;
    const callee = node.callee.name;
    if (callee !== 'createEffect' && callee !== 'onSettled') return;
    const cb = callee === 'createEffect'
      ? (node.arguments.length >= 2 ? node.arguments[1] : node.arguments[0])
      : node.arguments[0];
    if (!cb || (cb.type !== 'ArrowFunctionExpression' && cb.type !== 'FunctionExpression')) return;
    const line = cb.loc?.start?.line || node.loc?.start?.line || 0;
    if (hasNonCleanupReturn(cb)) {
      issues.push(`${relPath}:${line} ${callee} callback uses concise arrow return`);
    }
    for (const cleanupLine of findCleanupCalls(cb.body)) {
      issues.push(`${relPath}:${cleanupLine} onCleanup called inside ${callee}`);
    }
  });
  return issues;
}

const TARGET_DIRS = [
  path.join(srcDir, 'components/decks'),
  path.join(srcDir, 'pages/decks'),
];
const TARGET_FILES = [
  path.join(srcDir, 'components/SearchToggles.jsx'),
  path.join(srcDir, 'pages/Inventory.jsx'),
  path.join(srcDir, 'pages/CompetitiveDecklist.jsx'),
];

test('deck createEffect and onSettled callbacks never return non-cleanup values or call onCleanup', () => {
  const files = [...TARGET_DIRS.flatMap(walk), ...TARGET_FILES];
  const issues = [];
  for (const file of files) {
    issues.push(...scanSource(fs.readFileSync(file, 'utf8'), path.relative(srcDir, file)));
  }
  assert.deepEqual(issues, [], `Solid 2 effect rule violations:\n${issues.join('\n')}`);
});

test('scanner catches concise arrow returns and nested onCleanup calls', () => {
  const bad = [
    'import { createEffect, onSettled, onCleanup } from "solid-js";',
    'export function Demo(props) {',
    '  createEffect(() => props.x, (v) => props.onChange?.(v));',
    '  onSettled(() => { if (true) { onCleanup(() => {}); } });',
    '  return null;',
    '}',
  ].join('\n');
  const found = scanSource(bad, 'Demo.jsx');
  assert.equal(found.length, 2);
});
