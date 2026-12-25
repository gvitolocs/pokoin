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
    else if (/\.jsx$/.test(entry.name) && !entry.name.includes('.test.')) out.push(full);
  }
  return out;
}

const ID_START = /[A-Za-z_$]/;
const ID_PART = /[A-Za-z0-9_$]/;
/** A quote or a `/` opens a literal only where an expression can start. After a letter or `)` the
 *  same signs are prose (the apostrophe of `Don't`) or a division, and must not hide real code.
 *  `>` and `<` stay out of the set: a `/` after one of them is a closing tag, not a regular expression. */
const CODE_STARTERS = new Set(['(', ',', '=', ':', '{', '[', '!', '&', '|', '?', ';', '+', '-', '*', '%', '~', '^', '']);

/**
 * A copy of the source with comments, strings, template literals and regular expressions blanked
 * to spaces. Offsets and newlines survive, so a hit still names the line it stands on.
 */
function blankLiterals(source) {
  const chars = source.split('');
  const blank = (from, to) => {
    for (let k = from; k < to && k < chars.length; k += 1) if (chars[k] !== '\n') chars[k] = ' ';
  };
  const skipTo = (from, stop) => {
    const end = source.indexOf(stop, from);
    const to = end === -1 ? source.length : end + stop.length;
    blank(from, to);
    return to;
  };
  const skipQuoted = (from, quote) => {
    let j = from + 1;
    while (j < source.length) {
      if (source[j] === '\\') j += 2;
      else if (source[j] === quote) { j += 1; break; }
      else if (source[j] === '\n' && quote !== '`') break;
      else j += 1;
    }
    blank(from, j);
    return j;
  };
  const skipRegex = (from) => {
    let j = from + 1;
    let cls = false;
    while (j < source.length) {
      const c = source[j];
      if (c === '\n') break;
      if (c === '\\') j += 2;
      else if (c === '[') { cls = true; j += 1; }
      else if (c === ']') { cls = false; j += 1; }
      else if (c === '/' && !cls) { blank(from, j + 1); return j + 1; }
      else j += 1;
    }
    return from + 1; // a division after all
  };

  let i = 0;
  let prev = '';
  while (i < source.length) {
    const c = source[i];
    if (c === '/' && source[i + 1] === '/') { i = skipTo(i, '\n'); continue; }
    if (c === '/' && source[i + 1] === '*') { i = skipTo(i, '*/'); continue; }
    if (c === '"' || c === "'" || c === '`') {
      if (!CODE_STARTERS.has(prev)) { prev = c; i += 1; continue; }
      i = skipQuoted(i, c);
      prev = '"';
      continue;
    }
    if (c === '/' && CODE_STARTERS.has(prev)) { i = skipRegex(i); prev = '"'; continue; }
    if (!/\s/.test(c)) prev = c;
    i += 1;
  }
  return chars.join('');
}

/** Index of the sign closing the group opened at `open`, or -1 when it never closes. */
function groupEnd(text, open) {
  const pair = { '(': ')', '{': '}', '[': ']' }[text[open]];
  if (!pair) return -1;
  let depth = 0;
  for (let k = open; k < text.length; k += 1) {
    if (text[k] === text[open]) depth += 1;
    else if (text[k] === pair && (depth -= 1) === 0) return k;
  }
  return -1;
}

/** The value text of the `name={…}` attribute of one open tag, or null when it has none. */
function attribute(tag, name) {
  const at = new RegExp(`(^|[\\s])${name}\\s*=\\s*\\{`).exec(tag);
  if (!at) return null;
  const open = at.index + at[0].length - 1;
  const close = groupEnd(tag, open);
  return close === -1 ? null : tag.slice(open + 1, close);
}

/** The attribute names of one open tag, every `{…}` value of it cut away. */
function bareAttributes(tag) {
  let out = '';
  for (let k = 0; k < tag.length; k += 1) {
    if (tag[k] === '{') {
      const end = groupEnd(tag, k);
      k = end === -1 ? tag.length : end;
      continue;
    }
    out += tag[k];
  }
  return out;
}

/** Does the loop key its rows? `keyed={false}` is the one value that says it does not, and a bare
 *  `keyed` is the shorthand for it. An unkeyed loop is handed the item, which is what it reads. */
function isKeyed(tag) {
  const value = attribute(tag, 'keyed');
  if (value !== null) return value.trim() !== 'false';
  return /(^|\s)keyed(?![A-Za-z0-9_$])/.test(bareAttributes(tag));
}

/** Index of the `>` that ends an open tag started at `from`; -1 when the tag closes itself. */
function tagEnd(code, from) {
  let depth = 0;
  for (let k = from; k < code.length; k += 1) {
    const c = code[k];
    if (c === '{') depth += 1;
    else if (c === '}') depth -= 1;
    else if (depth === 0 && c === '/' && code[k + 1] === '>') return -1;
    else if (depth === 0 && c === '>') return k;
  }
  return -1;
}

/**
 * The children group that holds the callback. A loop may carry a note of its own between the tag and
 * the callback, so the first group that reads as an arrow wins; a child that opens with a tag rather
 * than a brace is not a callback this rule can read.
 */
function childrenGroup(code, from) {
  let i = from;
  for (let skip = 0; skip < 4; skip += 1) {
    while (i < code.length && /\s/.test(code[i])) i += 1;
    if (code[i] !== '{') return null;
    const close = groupEnd(code, i);
    if (close === -1) return null;
    const text = code.slice(i + 1, close);
    if (arrowEnd(text) !== -1) return { text, start: i + 1 };
    i = close + 1;
  }
  return null;
}

/** The `=>` that ends the parameter list of a callback, at group depth zero; -1 for anything else. */
function arrowEnd(text) {
  let depth = 0;
  for (let k = 0; k < text.length; k += 1) {
    const c = text[k];
    if (c === '(' || c === '[' || c === '{') depth += 1;
    else if (c === ')' || c === ']' || c === '}') depth -= 1;
    else if (depth === 0 && c === '=' && text[k + 1] === '>') return k;
  }
  return -1;
}

/** The name a callback gives its first item, or null when it takes it apart instead of naming it. */
function firstParamName(head) {
  let text = head.trim().replace(/^async\s+/, '');
  if (text.startsWith('(')) {
    const close = groupEnd(text, 0);
    if (close === -1) return null;
    text = text.slice(1, close);
  }
  const first = text.split(',')[0].trim();
  return ID_START.test(first) && /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(first) ? first : null;
}

/** Spans of nested arrows that bind `name` for themselves: inside them it is not this row. */
function shadowedSpans(text, name) {
  const spans = [];
  for (let k = 0; k < text.length; k += 1) {
    if (text[k] !== '(') continue;
    const close = groupEnd(text, k);
    if (close === -1) continue;
    if (!text.slice(k + 1, close).split(',').some((one) => one.trim() === name)) continue;
    let body = close + 1;
    while (body < text.length && /\s/.test(text[body])) body += 1;
    if (!text.startsWith('=>', body)) continue;
    body += 2;
    while (body < text.length && /\s/.test(text[body])) body += 1;
    const end = text[body] === '{' || text[body] === '(' ? groupEnd(text, body) : -1;
    spans.push([k, end === -1 ? text.length : end]);
  }
  return spans;
}

/**
 * Offsets in `body` (which starts at `base` in the file) where `name` stands for the row without
 * being read through a call. An attribute name of the same word, a longer identifier that starts
 * with it, and an argument handed to another function are not reads of the item: only `row.name`,
 * `row[0]` and the bare `row` that is passed on as a value are.
 */
function plainUses(name, body, base) {
  if (!name) return [];
  const hidden = shadowedSpans(body, name);
  const hits = [];
  let at = 0;
  while ((at = body.indexOf(name, at)) !== -1) {
    const end = at + name.length;
    const before = body.slice(0, at).trimEnd();
    const spread = before.endsWith('...');
    const glued = !spread && (before.endsWith('.') || ID_PART.test(before.slice(-1) || '')) || ID_PART.test(body[end] || '');
    if (!glued && !hidden.some(([from, to]) => at > from && at < to)) {
      let k = end;
      while (k < body.length && /\s/.test(body[k])) k += 1;
      const next = body[k];
      if (next !== '(' && next !== ')' && next !== '=') hits.push(base + at);
    }
    at = end;
  }
  return hits;
}

/** `line text` for every keyed loop of one source whose callback treats its accessor as the item. */
function findKeyedLoopMisuse(source) {
  const code = blankLiterals(source);
  const lines = source.split('\n');
  const bad = [];
  const tags = /<For(?![A-Za-z0-9_$])/g;
  let m;
  while ((m = tags.exec(code)) !== null) {
    const open = m.index + m[0].length;
    const close = tagEnd(code, open);
    if (close === -1) continue;
    const tag = code.slice(open, close);
    if (!isKeyed(tag)) continue;
    const callback = childrenGroup(code, close + 1);
    if (!callback) continue;
    const arrow = arrowEnd(callback.text);
    if (arrow === -1) continue;
    const name = firstParamName(callback.text.slice(0, arrow));
    if (!name) continue;
    const tail = callback.text.slice(arrow + 2);
    for (const at of plainUses(name, tail, callback.start + arrow + 2)) {
      const line = 1 + (code.slice(0, at).match(/\n/g) || []).length;
      bad.push(`${line} ${(lines[line - 1] || '').trim().slice(0, 72)}`);
    }
  }
  return bad;
}

test('a keyed For callback calls its accessor and never reads it as a value', () => {
  const bad = [];
  for (const file of walk(srcDir)) {
    for (const hit of findKeyedLoopMisuse(fs.readFileSync(file, 'utf8'))) {
      bad.push(`${path.relative(srcDir, file)}:${hit}`);
    }
  }
  assert.deepEqual(bad.sort(), [], [
    'A `<For … keyed=…>` hands its callback an accessor, not the item: read it as `row.name` and',
    'Solid prints the function, so the row shows the text "bound read" and nothing else.',
    'Call it first — `row().name`, `row={row()}`.',
    ...bad,
  ].join('\n'));
});

test('the loop is read whether the callback shares its line or stands on one of its own', () => {
  const oneLine = '<For each={rows()} keyed={(row) => row.key}>{(row) => <Row name={row().name} />}</For>';
  assert.deepEqual(findKeyedLoopMisuse(oneLine), []);

  const spread = [
    '<For',
    '  each={rows()}',
    '  keyed={(row) => row.key}',
    '  fallback={<Empty />}',
    '>',
    '  {(row) => (',
    '    <Row',
    '      row={row}',
    '      note={row.note}',
    '      {...row}',
    '    />',
    '  )}',
    '</For>',
    '',
  ].join('\n');
  assert.deepEqual(findKeyedLoopMisuse(spread), [
    '8 row={row}',
    '9 note={row.note}',
    '10 {...row}',
  ]);
});

test('keyed={false} is no key, and an unkeyed loop is handed the item itself', () => {
  const source = [
    '<For each={points()} keyed={false}>{(point) => <Dot x={point.x} />}</For>',
    '<For each={cards()}>{(card) => <Tile name={card.name} />}</For>',
    '<For each={slots()} keyed={(slot) => slot.id}>{(slot) => <Fan id={slot.id} />}</For>',
    '<For each={tiles()} keyed>{(tile) => <Tile name={tile.name} />}</For>',
  ].join('\n');
  assert.deepEqual(findKeyedLoopMisuse(source), [
    '3 <For each={slots()} keyed={(slot) => slot.id}>{(slot) => <Fan id={slot.i',
    '4 <For each={tiles()} keyed>{(tile) => <Tile name={tile.name} />}</For>',
  ]);
});

test('a row read in a comment, a string or a nested callback of the same name is no misuse', () => {
  const source = [
    '{/* <For each={rows()} keyed={(row) => row.key}>{(row) => row.name}</For> */}',
    "const sketch = '<For keyed={(row) => row.key}>{(row) => row.name}</For>';",
    '<For each={rows()} keyed={(row) => row.key}>{(row) => (',
    '  <li title="a row.name in prose" onClick={() => row().pick()}>',
    '    {shown().map((row) => row.label)}',
    '  </li>',
    ')}</For>',
    '<For each={rows()} keyed={(row) => row.key}>{(row) => <li>{row().group.map((row) => row.label)}</li>}</For>',
  ].join('\n');
  assert.deepEqual(findKeyedLoopMisuse(source), []);
});

test('a word that only looks like the row is no misuse: an attribute of that name, a longer name', () => {
  const source = [
    '<For each={rows()} keyed={(row) => row.key}>{(row) => (',
    '  <Row row={row()} note={rowLabel(row())} spread={props.pick(...row())} kept={untrack(row)} />',
    ')}</For>',
  ].join('\n');
  assert.deepEqual(findKeyedLoopMisuse(source), []);
});
