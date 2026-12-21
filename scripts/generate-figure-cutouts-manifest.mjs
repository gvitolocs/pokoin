#!/usr/bin/env node
/**
 * Generate market/src/figure-cutouts-manifest.js from a directory of verified
 * `figure-cutouts/<ver>.webp` files (or a newline-separated version list).
 *
 * Uses sorted base36 delta encoding for numeric `v<id>` versions so even 25,000+
 * cutouts add only ~11 KB gzipped to the client bundle and decode into a Set in ~1ms.
 *
 * Usage (--rev is required: a default would silently roll the CDN cache-bust back):
 *   node scripts/generate-figure-cutouts-manifest.mjs --dir /path/to/figure-cutouts --rev heal-7
 *   node scripts/generate-figure-cutouts-manifest.mjs --list versions.txt --rev heal-7
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, '..');
const OUT_FILE = path.join(REPO_ROOT, 'market/src/figure-cutouts-manifest.js');

export function encodeFigureCutoutVersions(versions) {
  const numeric = new Set();
  const extra = new Set();
  for (const raw of versions) {
    const v = String(raw || '').trim();
    if (!v || !/^[A-Za-z0-9._-]+$/.test(v)) continue;
    const m = /^v(\d+)$/.exec(v);
    if (m) {
      const n = Number(m[1]);
      if (Number.isSafeInteger(n) && n > 0) {
        numeric.add(n);
        continue;
      }
    }
    extra.add(v);
  }
  const sorted = [...numeric].sort((a, b) => a - b);
  const deltas = [];
  let prev = 0;
  for (const n of sorted) {
    deltas.push((n - prev).toString(36));
    prev = n;
  }
  return {
    count: sorted.length + extra.size,
    deltasB36: deltas.join(' '),
    extra: [...extra].sort(),
  };
}

export function renderManifestSource(rev, versions) {
  const { count, deltasB36, extra } = encodeFigureCutoutVersions(versions);
  // Wrap long delta strings cleanly at ~100 chars for readable git diffs
  const wrapped = deltasB36
    ? deltasB36.match(/.{1,100}(?:\s|$)/g).map((s) => s.trim()).filter(Boolean)
    : [];
  const deltaExpr = wrapped.length <= 1
    ? `'${wrapped[0] || ''}'`
    : `[\n${wrapped.map((line) => `  '${line}',`).join('\n')}\n].join(' ')`;
  const extraExpr = extra.length === 0
    ? '[]'
    : `[\n${extra.map((v) => `  '${v}',`).join('\n')}\n]`;

  return `/** Delta-encoded base36 manifest of verified AI-healed, pixel-locked RGBA figure cutouts
 * served from \`/card-images/figure-cutouts/<ver>.webp?v=<rev>\` on both CDN origins.
 * Total verified versions: ${count}.
 * Regenerate via \`node scripts/generate-figure-cutouts-manifest.mjs --dir <figure-cutouts> --rev <heal-N>\` (--rev required). */
export const FIGURE_CUTOUT_REV = '${rev}';

export const FIGURE_CUTOUT_V_DELTAS_B36 = ${deltaExpr};

export const FIGURE_CUTOUT_EXTRA = ${extraExpr};

export function decodeFigureCutoutVersions(
  deltasB36 = FIGURE_CUTOUT_V_DELTAS_B36,
  extra = FIGURE_CUTOUT_EXTRA,
) {
  const out = new Set();
  if (deltasB36) {
    let acc = 0;
    for (const tok of String(deltasB36).trim().split(/\\s+/)) {
      if (!tok) continue;
      const delta = Number.parseInt(tok, 36);
      if (Number.isFinite(delta) && delta > 0) {
        acc += delta;
        out.add(\`v\${acc}\`);
      }
    }
  }
  for (const v of extra) {
    if (v) out.add(v);
  }
  return out;
}

export const HEALED_FIGURE_CUTOUT_VERSIONS = decodeFigureCutoutVersions();
`;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  let dir = '';
  let listFile = '';
  let rev = '';
  let outFile = OUT_FILE;
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === '--dir') dir = args[++i] || '';
    else if (args[i] === '--list') listFile = args[++i] || '';
    else if (args[i] === '--rev') rev = (args[++i] || '').trim();
    else if (args[i] === '--out') outFile = args[++i] || outFile;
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
  if (dir) {
    for (const fn of fs.readdirSync(dir)) {
      if (fn.endsWith('.webp')) versions.push(fn.slice(0, -5));
    }
  }
  if (listFile) {
    for (const line of fs.readFileSync(listFile, 'utf8').split(/\r?\n/)) {
      const v = line.trim();
      if (v) versions.push(v);
    }
  }
  if (versions.length === 0) {
    console.error('No versions found. Pass --dir <figure-cutouts-dir> or --list <file>.');
    process.exit(1);
  }
  const src = renderManifestSource(rev, versions);
  fs.writeFileSync(outFile, src, 'utf8');
  console.log(`Wrote ${outFile} (${versions.length} versions, rev=${rev}, ${Buffer.byteLength(src)} bytes)`);
}
