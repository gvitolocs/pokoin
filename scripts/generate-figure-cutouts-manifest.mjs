#!/usr/bin/env node
/**
 * Generate market/src/figure-cutouts-manifest.js from a directory of verified
 * `figure-cutouts/<ver>.webp` files (or a newline-separated version list), and
 * market/src/figure-cutouts-denied.js from the card-level deny list.
 *
 * Uses sorted base36 delta encoding for numeric `v<id>` versions so even 25,000+
 * cutouts add only ~11 KB gzipped to the client bundle and decode into a Set in ~1ms.
 *
 * Every version listed in the withdrawn file is subtracted from whatever was collected,
 * so regenerating from a directory that still holds the rejected WebP files cannot put
 * a cut-out back into the manifest.
 *
 * Every card id listed in the denied file is written to the second module, decoded into a
 * Set of numbers: those printings are being shown a figure that is not theirs, so the site
 * draws them no cut-out at all. Which printing a cut-out fits is a measurement of that
 * card's own scan, not a fact about the row that happened to be asked to draw it, so no
 * printing is exempt from the list.
 *
 * Usage (--rev is required: a default would silently roll the CDN cache-bust back):
 *   node scripts/generate-figure-cutouts-manifest.mjs --dir /path/to/figure-cutouts --rev heal-7
 *   node scripts/generate-figure-cutouts-manifest.mjs --list versions.txt --rev heal-7
 * Options:
 *   --withdrawn FILE   withdrawn list instead of scripts/data/figure-cutouts-withdrawn.txt
 *   --denied FILE      deny list instead of scripts/data/figure-cutouts-denied-cards.txt
 *   --out FILE         manifest to write
 *   --denied-out FILE  denied module to write
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, '..');
const OUT_FILE = path.join(REPO_ROOT, 'market/src/figure-cutouts-manifest.js');
const DENIED_OUT_FILE = path.join(REPO_ROOT, 'market/src/figure-cutouts-denied.js');
// Absolute, so a run from any working directory subtracts the same committed list; exported for
// the test that guards that list against the manifest.
export const WITHDRAWN_FILE = path.join(REPO_ROOT, 'scripts/data/figure-cutouts-withdrawn.txt');
export const DENIED_FILE = path.join(REPO_ROOT, 'scripts/data/figure-cutouts-denied-cards.txt');

/**
 * One entry per line, matching `pattern`, an optional `# comment` after a tab or spaces.
 * Blank lines and whole-line comments are skipped; anything else is an error naming its
 * line, so a mistyped entry refuses nothing in silence instead of silently keeping a bad
 * cut-out live. Duplicates collapse.
 */
function parseEntryList(text, pattern, shape) {
  const entries = [];
  const seen = new Set();
  const lines = String(text ?? '').split(/\r?\n/);
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i].trim();
    if (!line || line.startsWith('#')) continue;
    const [entry, ...rest] = line.split(/\s+/);
    if (!pattern.test(entry) || (rest.length > 0 && !rest[0].startsWith('#'))) {
      throw new Error(
        `line ${i + 1} is not "${shape}" followed by an optional "# comment": ${JSON.stringify(line)}`,
      );
    }
    if (seen.has(entry)) continue;
    seen.add(entry);
    entries.push(entry);
  }
  return entries;
}

/** Versions a human rejected after looking at them, one `v<digits>` per line. */
export function parseWithdrawnList(text) {
  return parseEntryList(text, /^v\d+$/, 'v<digits>');
}

/** Printings that must not wear their version's cut-out, one `<ct_id>` per line. */
export function parseDeniedCardList(text) {
  return parseEntryList(text, /^\d+$/, '<ct_id>');
}

/** Split collected versions into the ones the manifest may carry and the withdrawn ones
 * taken out of it. */
export function subtractWithdrawnVersions(versions, withdrawn) {
  const blocked = new Set(withdrawn);
  const kept = [];
  const removed = [];
  for (const version of versions) {
    if (blocked.has(version)) removed.push(version);
    else kept.push(version);
  }
  return { kept, removed };
}

/** Sorted, de-duplicated positive integers as a base36 delta stream. */
export function encodeDeltaNumbers(values) {
  const numbers = [...new Set(values.map((value) => Number(value)))]
    .filter((n) => Number.isSafeInteger(n) && n > 0)
    .sort((a, b) => a - b);
  const deltas = [];
  let prev = 0;
  for (const n of numbers) {
    deltas.push((n - prev).toString(36));
    prev = n;
  }
  return { count: numbers.length, deltasB36: deltas.join(' ') };
}

export function encodeFigureCutoutVersions(versions) {
  const numeric = [];
  const extra = new Set();
  for (const raw of versions) {
    const v = String(raw || '').trim();
    if (!v || !/^[A-Za-z0-9._-]+$/.test(v)) continue;
    const m = /^v(\d+)$/.exec(v);
    if (m) {
      const n = Number(m[1]);
      if (Number.isSafeInteger(n) && n > 0) {
        numeric.push(n);
        continue;
      }
    }
    extra.add(v);
  }
  const { count, deltasB36 } = encodeDeltaNumbers(numeric);
  return { count: count + extra.size, deltasB36, extra: [...extra].sort() };
}

/** The JS expression for a long base36 stream: one string, or a wrapped array of them,
 * joined at read time so a git diff of a regenerated list stays readable. */
function deltaExpression(deltasB36) {
  const wrapped = deltasB36
    ? deltasB36.match(/.{1,100}(?:\s|$)/g).map((part) => part.trim()).filter(Boolean)
    : [];
  return wrapped.length <= 1
    ? `'${wrapped[0] || ''}'`
    : `[\n${wrapped.map((line) => `  '${line}',`).join('\n')}\n].join(' ')`;
}

export function renderManifestSource(rev, versions) {
  const { count, deltasB36, extra } = encodeFigureCutoutVersions(versions);
  const extraExpr = extra.length === 0
    ? '[]'
    : `[\n${extra.map((v) => `  '${v}',`).join('\n')}\n]`;

  return `/** Delta-encoded base36 manifest of verified AI-healed, pixel-locked RGBA figure cutouts
 * served from \`/card-images/figure-cutouts/<ver>.webp?v=<rev>\` on both CDN origins.
 * Total verified versions: ${count}.
 * Cut-outs withdrawn after review (\`scripts/data/figure-cutouts-withdrawn.txt\`) are subtracted on
 * every run, so they are never listed even while their files remain in the source directory.
 * A version listed here is still refused for the printings named by
 * \`market/src/figure-cutouts-denied.js\`: a cut-out is one printing's picture, and the others of the
 * version are being shown something that is not theirs.
 * Regenerate via \`node scripts/generate-figure-cutouts-manifest.mjs --dir <figure-cutouts> --rev <heal-N>\` (--rev required). */
export const FIGURE_CUTOUT_REV = '${rev}';

export const FIGURE_CUTOUT_V_DELTAS_B36 = ${deltaExpression(deltasB36)};

export const FIGURE_CUTOUT_EXTRA = ${extraExpr};

export function decodeFigureCutoutNumbers(deltasB36 = '') {
  const out = new Set();
  if (deltasB36) {
    let acc = 0;
    for (const tok of String(deltasB36).trim().split(/\\s+/)) {
      if (!tok) continue;
      const delta = Number.parseInt(tok, 36);
      if (Number.isFinite(delta) && delta > 0) {
        acc += delta;
        out.add(acc);
      }
    }
  }
  return out;
}

export function decodeFigureCutoutVersions(
  deltasB36 = FIGURE_CUTOUT_V_DELTAS_B36,
  extra = FIGURE_CUTOUT_EXTRA,
) {
  const out = new Set([...decodeFigureCutoutNumbers(deltasB36)].map((n) => \`v\${n}\`));
  for (const v of extra) {
    if (v) out.add(v);
  }
  return out;
}

export const HEALED_FIGURE_CUTOUT_VERSIONS = decodeFigureCutoutVersions();
`;
}

export function renderDeniedSource(ids, manifestModule = 'figure-cutouts-manifest.js') {
  const { count, deltasB36 } = encodeDeltaNumbers(ids);
  return `/* Auto-generated list of printings that must not be served their version's generated
 * figure cut-out (\`FIGURE_CUTOUT_DENIED_CARDS\`, ${count} card ids as \`ct_id\`): the cut-out of their
 * version was drawn on another printing's scan. Filled from a pixel measurement of each scan
 * against that cut-out, one line per card in \`scripts/data/figure-cutouts-denied-cards.txt\`; see
 * docs/FIGURE_MASKS.md, "Which printings a cut-out fits". Written by
 * scripts/generate-figure-cutouts-manifest.mjs. */
import { decodeFigureCutoutNumbers } from './${manifestModule}';

const DENIED_CARD_DELTAS_B36 = ${deltaExpression(deltasB36)};

export const FIGURE_CUTOUT_DENIED_COUNT = ${count};

export const FIGURE_CUTOUT_DENIED_CARDS = decodeFigureCutoutNumbers(DENIED_CARD_DELTAS_B36);
`;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  let dir = '';
  let listFile = '';
  let rev = '';
  let outFile = OUT_FILE;
  let deniedOutFile = DENIED_OUT_FILE;
  let withdrawnFile = WITHDRAWN_FILE;
  let deniedFile = DENIED_FILE;
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === '--dir') dir = args[++i] || '';
    else if (args[i] === '--list') listFile = args[++i] || '';
    else if (args[i] === '--rev') rev = (args[++i] || '').trim();
    else if (args[i] === '--out') outFile = args[++i] || outFile;
    else if (args[i] === '--denied-out') deniedOutFile = args[++i] || deniedOutFile;
    else if (args[i] === '--withdrawn') withdrawnFile = path.resolve(args[++i] || withdrawnFile);
    else if (args[i] === '--denied') deniedFile = path.resolve(args[++i] || deniedFile);
  }
  if (!rev) {
    console.error('--rev is required: a default would roll FIGURE_CUTOUT_REV back, and every CDN edge would keep serving the previous cutouts under the stale URL.');
    process.exit(1);
  }
  if (!/^[A-Za-z0-9._-]+$/.test(rev)) {
    console.error(`--rev ${JSON.stringify(rev)} is not a URL-safe token ([A-Za-z0-9._-]+).`);
    process.exit(1);
  }
  const versions = [];
  const sources = [];
  if (dir) {
    for (const fn of fs.readdirSync(dir)) {
      if (fn.endsWith('.webp')) versions.push(fn.slice(0, -5));
    }
    sources.push(`--dir ${dir}`);
  }
  if (listFile) {
    for (const line of fs.readFileSync(listFile, 'utf8').split(/\r?\n/)) {
      const v = line.trim();
      if (v) versions.push(v);
    }
    sources.push(`--list ${listFile}`);
  }
  if (versions.length === 0) {
    console.error('No versions found. Pass --dir <figure-cutouts-dir> or --list <file>.');
    process.exit(1);
  }
  let withdrawn;
  try {
    withdrawn = parseWithdrawnList(fs.readFileSync(withdrawnFile, 'utf8'));
  } catch (err) {
    console.error(`Cannot read the withdrawn list ${withdrawnFile}: ${err.message}`);
    if (err.code === 'ENOENT') {
      console.error('A missing withdrawn list is never treated as an empty one: it would return every cut-out withdrawn after review.');
    }
    process.exit(1);
  }
  // A missing deny list is read the same way as a missing withdrawn one: treating it as empty
  // would put every denied cut-out back onto the cards it was refused to.
  let denied;
  try {
    denied = parseDeniedCardList(fs.readFileSync(deniedFile, 'utf8'));
  } catch (err) {
    console.error(`Cannot read the denied-card list ${deniedFile}: ${err.message}`);
    if (err.code === 'ENOENT') {
      console.error('An empty deny list is a file with nothing but comments in it, not a missing one.');
    }
    process.exit(1);
  }
  const { kept, removed } = subtractWithdrawnVersions(versions, withdrawn);
  const { count } = encodeFigureCutoutVersions(kept);
  if (count === 0) {
    console.error('Every collected version is withdrawn: refusing to write a manifest with no cut-outs.');
    process.exit(1);
  }
  const src = renderManifestSource(rev, kept);
  fs.writeFileSync(outFile, src, 'utf8');
  const deniedSrc = renderDeniedSource(denied, path.basename(outFile));
  fs.writeFileSync(deniedOutFile, deniedSrc, 'utf8');
  console.log(`Found ${versions.length} cut-out versions in ${sources.join(' + ')}.`);
  console.log(`Withdrawn list ${withdrawnFile}: ${withdrawn.length} entries, ${removed.length} of them present and removed.`);
  console.log(`Denied cards ${deniedFile}: ${denied.length} printings refused their version's cut-out.`);
  console.log(`Wrote ${outFile} (${count} versions after withdrawal, rev=${rev}, ${Buffer.byteLength(src)} bytes)`);
  console.log(`Wrote ${deniedOutFile} (${denied.length} card ids, ${Buffer.byteLength(deniedSrc)} bytes)`);
}
