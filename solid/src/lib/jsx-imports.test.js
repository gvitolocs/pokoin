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
    else if (/\.jsx?$/.test(entry.name) && !entry.name.includes('.test.')) out.push(full);
  }
  return out;
}

const ID_START = /[A-Za-z_$]/;
const ID_PART = /[A-Za-z0-9_$]/;
/** Keywords after which a `<` opens JSX rather than comparing (`return <Show>…</Show>`). */
const WORDS_BEFORE_JSX = new Set([
  'return', 'case', 'do', 'else', 'default', 'in', 'of', 'new', 'await', 'yield',
  'typeof', 'void', 'delete', 'extends', 'instanceof',
]);
const RESERVED = new Set([...WORDS_BEFORE_JSX, 'function', 'class', 'const', 'let', 'var', 'async', 'from',
  'import', 'export', 'if', 'for', 'while', 'switch', 'break', 'continue', 'throw', 'try', 'catch',
  'finally', 'super', 'this', 'true', 'false', 'null', 'undefined', 'as', 'static', 'get', 'set']);

/** Would a `<` found right here start an element? True after `(`, `,`, `=`, `=>`, `return`, … */
function atExpressionPosition(prev) {
  if (!prev) return true;
  if (prev.t === 'punct') return prev.v !== ')' && prev.v !== ']';
  if (prev.t === 'ident') return WORDS_BEFORE_JSX.has(prev.v);
  return false;
}

/**
 * One pass over a source file that tracks whether the current offset is JS code, a JSX tag
 * (attribute position), JSX children (text position), a template literal or a string/comment.
 * Returns the component (`<Foo>`, `<Foo.Bar>`) names the file renders, each with the line it
 * opens on, plus a copy of the source with everything that is not JS code blanked out — that
 * copy is what the name-collection pass reads, so a word inside prose, a comment or a string
 * can never look like a declaration.
 */
function parseSource(source) {
  const used = [];
  const chars = source.split('');
  const blank = (from, to) => {
    for (let k = from; k < to && k < chars.length; k += 1) if (chars[k] !== '\n') chars[k] = ' ';
  };
  let i = 0;
  let line = 1;
  let prev = null;
  // Region stack: 'code' | 'tag' | 'jsx' | 'tmpl', each counting its own open braces.
  const stack = [{ mode: 'code', depth: 0 }];
  const top = () => stack[stack.length - 1];

  const skipLineComment = (from) => {
    const nl = source.indexOf('\n', from);
    const to = nl === -1 ? source.length : nl;
    blank(from, to);
    return to;
  };
  const skipBlockComment = (from) => {
    const end = source.indexOf('*/', from + 2);
    const to = end === -1 ? source.length : end + 2;
    for (let k = from; k < to; k += 1) if (source[k] === '\n') line += 1;
    blank(from, to);
    return to;
  };
  const skipQuoted = (from, quote, escapes) => {
    let j = from + 1;
    while (j < source.length) {
      if (escapes && source[j] === '\\') j += 2;
      else if (source[j] === quote) return j + 1;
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
      else if (c === '/' && !cls) {
        j += 1;
        while (j < source.length && /[a-z]/.test(source[j])) j += 1;
        blank(from, j);
        return j;
      } else j += 1;
    }
    return from + 1; // not a literal after all: just a division sign
  };
  const readTagName = (from) => {
    let j = from;
    while (j < source.length && (ID_PART.test(source[j]) || source[j] === '.' || source[j] === ':')) j += 1;
    return j;
  };
  /** `<Name`, `<Name.`, `<>` at `from`. Only a real element name is recorded. */
  const openElement = (nameStart) => {
    if (nameStart >= source.length) return false;
    if (source[nameStart] === '>') { // fragment
      blank(i, nameStart);
      stack.push({ mode: 'jsx', depth: 0, name: '' });
      i = nameStart + 1;
      return true;
    }
    if (!ID_START.test(source[nameStart])) return false;
    const end = readTagName(nameStart);
    const name = source.slice(nameStart, end);
    if (/^[A-Z]/.test(name)) used.push({ name, root: name.split(/[.:]/)[0], line });
    stack.push({ mode: 'tag', depth: 0, name });
    blank(i, end);
    i = end;
    return true;
  };

  while (i < source.length) {
    const region = top();
    const ch = source[i];

    if (region.mode === 'jsx') {
      // Children: prose. Quotes and apostrophes here are text, not string delimiters.
      if (ch === '\n') { line += 1; i += 1; continue; }
      if (ch === '{') { stack.push({ mode: 'code', depth: 0 }); i += 1; continue; }
      if (ch === '<' && source[i + 1] === '/') {
        const to = Math.min(source.indexOf('>', i + 2) + 1 || i + 2, source.length);
        for (let k = i; k < to; k += 1) if (source[k] === '\n') line += 1;
        blank(i, to);
        for (let k = stack.length - 1; k >= 0; k -= 1) if (stack[k].mode === 'jsx') { stack.length = k; break; }
        i = to;
        continue;
      }
      if (ch === '<') { i += 1; if (openElement(i)) continue; i -= 1; }
      blank(i, i + 1);
      i += 1;
      continue;
    }

    if (region.mode === 'tag') {
      if (ch === '\n') { line += 1; i += 1; continue; }
      if (/\s/.test(ch)) { blank(i, i + 1); i += 1; continue; }
      if (ch === '"' || ch === "'") { const to = skipQuoted(i, ch, false); blank(i, to); i = to; continue; }
      if (ch === '{') { blank(i, i + 1); stack.push({ mode: 'code', depth: 0 }); i += 1; continue; }
      if (ch === '/' && source[i + 1] === '>') { blank(i, i + 2); stack.pop(); i += 2; continue; }
      if (ch === '>') {
        blank(i, i + 1);
        stack.pop();
        stack.push({ mode: 'jsx', depth: 0, name: region.name });
        i += 1;
        continue;
      }
      blank(i, i + 1);
      i += 1;
      continue;
    }

    if (region.mode === 'tmpl') {
      if (ch === '`') { blank(i, i + 1); stack.pop(); i += 1; prev = { t: 'str' }; continue; }
      if (ch === '\\') { blank(i, i + 2); i += 2; continue; }
      if (ch === '$' && source[i + 1] === '{') { blank(i, i + 2); stack.push({ mode: 'code', depth: 0 }); i += 2; continue; }
      if (ch === '\n') line += 1;
      blank(i, i + 1);
      i += 1;
      continue;
    }

    // code
    if (ch === '\n') { line += 1; i += 1; continue; }
    if (/\s/.test(ch)) { i += 1; continue; }
    if (ch === '/' && source[i + 1] === '/') { i = skipLineComment(i); continue; }
    if (ch === '/' && source[i + 1] === '*') { i = skipBlockComment(i); continue; }
    if (ch === '"' || ch === "'") { const to = skipQuoted(i, ch, true); blank(i, to); prev = { t: 'str' }; i = to; continue; }
    if (ch === '`') { blank(i, i + 1); stack.push({ mode: 'tmpl', depth: 0 }); i += 1; continue; }
    if (ch === '/' && atExpressionPosition(prev)) { const to = skipRegex(i); prev = { t: 'str' }; i = to; continue; }
    if (ch === '{') { region.depth += 1; prev = { t: 'punct', v: '{' }; i += 1; continue; }
    if (ch === '}') {
      if (region.depth > 0) region.depth -= 1;
      else if (stack.length > 1) stack.pop();
      prev = { t: 'punct', v: '}' };
      i += 1;
      continue;
    }
    if (ch === '<' && atExpressionPosition(prev) && openElement(i + 1)) continue;
    if (ID_START.test(ch)) {
      let j = i;
      while (j < source.length && ID_PART.test(source[j])) j += 1;
      prev = { t: 'ident', v: source.slice(i, j) };
      i = j;
      continue;
    }
    if (/[0-9]/.test(ch)) {
      let j = i;
      while (j < source.length && /[0-9a-fA-FxXoObBn._]/.test(source[j])) j += 1;
      prev = { t: 'num' };
      i = j;
      continue;
    }
    prev = { t: 'punct', v: ch };
    i += 1;
  }

  return { used, code: chars.join('') };
}

/** Index of the `)` closing the `(` at `open`, or -1 when the group never closes. */
function matchingParen(code, open) {
  let depth = 0;
  for (let k = open; k < code.length; k += 1) {
    if (code[k] === '(') depth += 1;
    else if (code[k] === ')' && (depth -= 1) <= 0) return k;
  }
  return -1;
}

/** Reads a balanced `(...)` group of `code` that ends at `close`, and collects its parameter names. */
function collectParams(code, close, out) {
  let depth = 0;
  for (let k = close; k >= 0; k -= 1) {
    const c = code[k];
    if (c === ')') depth += 1;
    else if (c === '(') depth -= 1;
    if (depth === 0) {
      collectIdentifiers(code.slice(k + 1, close), out);
      return;
    }
  }
}

/** Collects every standalone identifier of a binding-ish text (skips `a.b` members and keywords). */
function collectIdentifiers(text, out) {
  const re = /(^|[^.\w$])([A-Za-z_$][\w$]*)/g;
  let m;
  while ((m = re.exec(text)) !== null) {
    const word = m[2];
    if (!RESERVED.has(word)) out.add(word);
  }
}

/**
 * Everything a file binds by itself: imports, functions, classes, `const`/`let`/`var`
 * (including destructured and renamed bindings), parameters and catch bindings.
 */
function collectBoundNames(code) {
  const names = new Set();

  // import clauses: default, namespace and the named list (alias included).
  const importRe = /(^|[^.\w$])import\s+/g;
  let m;
  while ((m = importRe.exec(code)) !== null) {
    let j = m.index + m[0].length;
    let depth = 0;
    let clauseEnd = -1;
    while (j < code.length) {
      const c = code[j];
      if (c === '(' || c === '[' || c === '{') depth += 1;
      else if (c === ')' || c === ']' || c === '}') depth -= 1;
      else if (depth === 0 && code.startsWith('from', j) && /\s/.test(code[j - 1]) && !ID_PART.test(code[j + 4] || '')) {
        clauseEnd = j;
        break;
      } else if (depth === 0 && (c === ';' || c === '\n')) break;
      j += 1;
    }
    if (clauseEnd === -1) continue;
    const clause = code.slice(m.index + m[0].length, clauseEnd);
    const braces = [];
    const flat = clause.replace(/\{([^{}]*)\}/g, (_, inner) => {
      braces.push(inner);
      return ' ';
    });
    collectIdentifiers(flat, names);
    for (const inner of braces) collectIdentifiers(inner, names);
  }

  // function/class declarations and their parameters
  const namedFnRe = /(^|[^.\w$])(?:function\*?|class)\s+([A-Za-z_$][\w$]*)\s*\(/g;
  while ((m = namedFnRe.exec(code)) !== null) {
    names.add(m[2]);
    const open = m.index + m[0].length - 1;
    const close = matchingParen(code, open);
    if (close !== -1) collectIdentifiers(code.slice(open + 1, close), names);
  }

  // `const`/`let`/`var` headers, up to the initializer, the next declarator or the statement end
  const declRe = /(^|[^.\w$])(?:const|let|var)\s+/g;
  while ((m = declRe.exec(code)) !== null) {
    let j = m.index + m[0].length;
    let depth = 0;
    let end = j;
    while (j < code.length) {
      const c = code[j];
      if (c === '(' || c === '[' || c === '{') depth += 1;
      else if (c === ')' || c === ']' || c === '}') depth -= 1;
      else if (depth === 0 && (c === '=' || c === ';' || c === '\n')) break;
      else if (depth === 0 && (code.startsWith(' of ', j) || code.startsWith(' in ', j))) break;
      if (!/\s/.test(c)) end = j + 1;
      j += 1;
    }
    collectIdentifiers(code.slice(m.index + m[0].length, end), names);
  }

  // arrows (params before `=>`), method shorthand and any other `(...)` that opens a block
  const arrowRe = /=>/g;
  while ((m = arrowRe.exec(code)) !== null) {
    let j = m.index - 1;
    while (j >= 0 && /\s/.test(code[j])) j -= 1;
    if (code[j] === ')') collectParams(code, j, names);
    else if (j >= 0 && ID_PART.test(code[j])) {
      let k = j;
      while (k >= 0 && ID_PART.test(code[k])) k -= 1;
      collectIdentifiers(code.slice(k + 1, j + 1), names);
    }
  }
  // method shorthand (`render(Gabbro) {`) — an identifier, a balanced group, then a block
  const headRe = /(^|[^.\w$])([A-Za-z_$][\w$]*)\s*\(/g;
  while ((m = headRe.exec(code)) !== null) {
    const open = m.index + m[0].length - 1;
    const close = matchingParen(code, open);
    if (close === -1) continue;
    let k = close + 1;
    while (k < code.length && /\s/.test(code[k])) k += 1;
    if (code[k] !== '{') continue;
    collectIdentifiers(code.slice(open + 1, close), names);
  }

  return names;
}

/** `line name` for every uppercase element the file uses without importing or declaring it. */
function findUnresolvedElements(source) {
  const { used, code } = parseSource(source);
  const bound = collectBoundNames(code);
  const bad = [];
  for (const el of used) {
    if (bound.has(el.root)) continue;
    bad.push(`${el.line} ${el.root}`);
  }
  return bad;
}

test('every JSX element under solid/src is imported or declared in its own file', () => {
  const bad = [];
  for (const file of walk(srcDir)) {
    for (const hit of findUnresolvedElements(fs.readFileSync(file, 'utf8'))) {
      bad.push(`${path.relative(srcDir, file)}:${hit}`);
    }
  }
  assert.deepEqual(bad.sort(), [], `JSX element(s) rendered without an import or a local declaration:\n${bad.join('\n')}`);
});

test('a component used without an import is reported, with the import it is not', () => {
  const lines = [
    "import { Show } from 'solid-js';",
    'export function DefaultsBar() {',
    '  return (',
    '    <Show when={true}>',
    '      <SilverPricingGate compact />',
    '    </Show>',
    '  );',
    '}',
    '',
  ];
  assert.deepEqual(findUnresolvedElements(lines.join('\n')), ['5 SilverPricingGate']);

  lines.splice(1, 0, "import { SilverPricingGate } from '../pricer/PricerProgressBar.jsx';");
  assert.deepEqual(findUnresolvedElements(lines.join('\n')), []);
});

test('words inside strings, template literals, comments and JSX prose are not elements', () => {
  const source = [
    "const tag = '<Zoner /> and <Antler>plain</Antler>';",
    'const tpl = `<Quiller>{x}</Quiller>`;',
    'const msg = () => `qty ${count < 3 ? 1 : 2} and <Sphene> left`;',
    '// <Moth /> in the note above',
    '/* <Beetle /> and <Weevil /> */',
    '/** @type {Array<BeetleType>} */',
    "const prose = () => <p>Don't let a `Gabbro` ship; 1996's best</p>;",
    'export const Board = () => <div>{"<Locust />"}</div>;',
  ].join('\n');
  assert.deepEqual(findUnresolvedElements(source), []);
});

test('a `<` that compares, or a generic, is not an element', () => {
  const source = [
    'import { For, Show } from "solid-js";',
    'const shown = () => items.length < Amber;',
    'const fewer = a < Beryl ? 1 : 2;',
    'const scaled = (n) => (n * 100 < Cobalt ? n : 0);',
    'const picked = cast<Dioptase>(value);',
    'export const Grid = () => (',
    '  <Show when={items.length < 4}>',
    '    <For each={items}>{(Albite) => <Albite />}</For>',
    '  </Show>',
    ');',
  ].join('\n');
  assert.deepEqual(findUnresolvedElements(source), []);
});

test('a member element resolves through its object and a local component through its declaration', () => {
  const source = [
    "import * as Icons from './icons.jsx';",
    "import Desk from './Desk.jsx';",
    'const { Rainbow } = palette;',
    'function Gabbro() {',
    '  return null;',
    '}',
    'export const Page = () => (<div><Icons.Arrow /><Desk.Lane /><Rainbow /><Gabbro /><Obsidian /></div>);',
  ].join('\n');
  assert.deepEqual(findUnresolvedElements(source), ['7 Obsidian']);
});
