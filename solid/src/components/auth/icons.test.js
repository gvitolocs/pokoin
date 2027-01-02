import fs from 'node:fs';
import path from 'node:path';
import assert from 'node:assert/strict';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const srcDir = path.resolve(here, '../..');

/** The names `icons.jsx` draws, read out of the object literal that keeps them. */
function drawnMarks(source) {
  const open = source.indexOf('const PATHS = {');
  const body = source.slice(open, source.indexOf('\n};', open));
  return new Set([...body.matchAll(/^ {2}(\w+): \(\) =>/gm)].map((m) => m[1]));
}

const AUTH_MODULE = /from '[^']*(?:auth\/icons\.jsx|auth\/ask\.jsx|\.\/icons\.jsx|\.\/ask\.jsx)'/;
const RENDERS = /<(?:AuthIcon|Said|Facts)[\s/>]/;
// A mark is named by an attribute (`icon="tick"`, `icon={on ? 'eye' : 'eyeOff'}`) or by a table entry (`icon: 'lock'`).
const NAMED = /(?:^|[^.\w$])(?:name|icon|toolIcon)=(?:"(\w+)"|'(\w+)'|\{([^}]*)\})/g;
const IN_BRACES = /["'`](\w+)["'`]/g;
const TABLED = /(?:^|[^.\w$])icon:\s*["'](\w+)["']/g;
const COMMENTS = /\/\*[\s\S]*?\*\/|^\s*\/\/.*$/gm;

/** Inside a quoted run of a line sits prose, which never names a mark. */
function inQuotes(line, at) {
  const before = line.slice(0, at);
  return [before.match(/(?<!\\)"/g), before.match(/(?<!\\)'/g)].some((runs) => runs && runs.length % 2 === 1);
}

/** `line name` for every mark a source file names. */
function namedMarks(source) {
  const out = [];
  source.replace(COMMENTS, '').split('\n').forEach((line, index) => {
    NAMED.lastIndex = 0;
    let named = NAMED.exec(line);
    while (named !== null) {
      if (named[1] || named[2]) {
        if (!inQuotes(line, named.index)) out.push(`${index + 1} ${named[1] || named[2]}`);
      } else {
        for (const word of named[3].matchAll(IN_BRACES)) out.push(`${index + 1} ${word[1]}`);
      }
      named = NAMED.exec(line);
    }
    for (const entry of line.matchAll(TABLED)) {
      if (!inQuotes(line, entry.index)) out.push(`${index + 1} ${entry[1]}`);
    }
  });
  return out;
}

function walk(dir) {
  const files = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) files.push(...walk(full));
    else if (full.endsWith('.jsx') && !full.includes('.test.')) files.push(full);
  }
  return files;
}

/** The pages and parts that hand a name to a mark, directly or through `Said` and `Facts`. */
function iconSources() {
  return walk(srcDir)
    .map((file) => [path.relative(srcDir, file), fs.readFileSync(file, 'utf8')])
    .filter(([, source]) => AUTH_MODULE.test(source) && RENDERS.test(source));
}

test('every mark the sign-in pages name is drawn', () => {
  const drawn = drawnMarks(fs.readFileSync(path.join(here, 'icons.jsx'), 'utf8'));
  assert.ok(drawn.has('person') && drawn.has('lock'), 'the icon list itself was not read');
  const bad = [];
  for (const [file, source] of iconSources()) {
    for (const hit of namedMarks(source)) if (!drawn.has(hit.split(' ')[1])) bad.push(`${file}:${hit}`);
  }
  assert.deepEqual(bad.sort(), [], `an icon name with no drawing:\n${bad.join('\n')}`);
});

test('attributes, expressions and state tables are all read as names', () => {
  const source = [
    "import AuthIcon from '../components/auth/icons.jsx';",
    "const SAID = { blocked: { icon: 'lock' }, busy: { icon: 'again' } };",
    '<p class="as-never"><AuthIcon name="person" />It can never spend.</p>',
    '<AuthIcon name={shown() ? "eyeOff" : "eye"} />',
    '<Said state="empty" icon="cart" title="A basket" />',
    '<AuthIcon name={SAID[end()].icon} />',
  ].join('\n');
  assert.deepEqual(namedMarks(source), ['2 lock', '2 again', '3 person', '4 eyeOff', '4 eye', '5 cart']);
});

test('a name written in a comment or in a sentence is not an icon', () => {
  const source = [
    "import AuthIcon from './icons.jsx';",
    '/* AuthIcon name="again" was the old drawing */',
    "const help = 'the button says name=\"cart\" below';",
    '<AuthIcon name="cart" />',
  ].join('\n');
  assert.deepEqual(namedMarks(source), ['4 cart']);
});

test('a name that is not drawn is still reported, with the line it is on', () => {
  const source = ['<Facts toolIcon="screen" />', '<Said icon="phoneTick" />', "const SAID = { gone: { icon: 'hover' } };"].join('\n');
  assert.deepEqual(namedMarks(source), ['1 screen', '2 phoneTick', '3 hover']);
});

test('an unknown name draws nothing instead of stopping the page', () => {
  const source = fs.readFileSync(path.join(here, 'icons.jsx'), 'utf8');
  assert.match(source, /PATHS\[props\.name\]\?\.\(\)/);
});
