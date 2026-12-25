import fs from 'node:fs';
import path from 'node:path';
import assert from 'node:assert/strict';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const srcDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

/** The short name is only ever shown beside the pill that says what it is. */
const PILL = /class="(?:[^"]*\b)(?:chat-dock-ai-pill|nav-msg-ai-pill)\b/;
const NAME_USE = /\{\s*POKO_DISPLAY\s*\}/g;

function walk(dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...walk(full));
    else if (entry.name.endsWith('.jsx') && !entry.name.includes('.test.')) out.push(full);
  }
  return out;
}

/**
 * `line <source>` for every `{POKO_DISPLAY}` rendered as an element's own text with no
 * AI pill on that line or the two below it. A use that ends an attribute, a prop or a
 * string template (`title={POKO_DISPLAY}`, `${POKO_DISPLAY}`) names the assistant in an
 * attribute or a sentence, not as row text, so it is not the shape this rule guards.
 */
function findPilllessNames(source) {
  const lines = source.split('\n');
  const bad = [];
  lines.forEach((line, index) => {
    NAME_USE.lastIndex = 0;
    let match = NAME_USE.exec(line);
    while (match !== null) {
      const before = line.slice(0, match.index).trimEnd();
      const isText = before === '' || before.endsWith('>') || before.endsWith('}');
      if (isText && !PILL.test(lines.slice(index, index + 3).join('\n'))) bad.push(`${index + 1} ${line.trim()}`);
      match = NAME_USE.exec(line);
    }
  });
  return bad;
}

test('every short assistant name rendered as row text is followed by an AI pill', () => {
  const bad = [];
  for (const file of walk(srcDir)) {
    for (const hit of findPilllessNames(fs.readFileSync(file, 'utf8'))) {
      bad.push(`${path.relative(srcDir, file)}:${hit}`);
    }
  }
  assert.deepEqual(bad.sort(), [], `POKO_DISPLAY rendered without an AI pill:\n${bad.join('\n')}`);
});

test('a pill on the name line or the two below it counts, one further away does not', () => {
  const rowWithPill = (gap) => {
    const lines = ['<span class="row">', '  {POKO_DISPLAY}'];
    for (let k = 0; k < gap; k += 1) lines.push('  <span>·</span>');
    lines.push('  <span class="chat-dock-ai-pill">AI</span>');
    return lines.join('\n');
  };
  assert.deepEqual(findPilllessNames(rowWithPill(0)), []);
  assert.deepEqual(findPilllessNames(rowWithPill(1)), []);
  assert.deepEqual(findPilllessNames(rowWithPill(2)), ['2 {POKO_DISPLAY}']);

  const noPill = '<div class="row">\n  <span class="nav-msg-poko-name">{POKO_DISPLAY}</span>\n</div>';
  assert.deepEqual(findPilllessNames(noPill), ['2 <span class="nav-msg-poko-name">{POKO_DISPLAY}</span>']);
});

test('the name in a prop, a template or a bare argument is not row text', () => {
  const source = [
    "const label = () => (poko() ? POKO_DISPLAY : name());",
    'const open = () => openThread(POKO_PEER, POKO_DISPLAY);',
    'const row = <span title={POKO_DISPLAY}>{"x"}</span>;',
    'const aria = () => `chat with ${POKO_DISPLAY}`;',
  ].join('\n');
  assert.deepEqual(findPilllessNames(source), []);
});
