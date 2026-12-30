#!/usr/bin/env node
/**
 * Carry the recent releases' hashed SPA chunks into a new pokoin-web upload.
 *
 *   node scripts/carry-web-release-chunks.mjs dist-web --release <sha> [--from https://pokoin.com]
 *     [--keep 2] [--hours 24]
 *
 * A Workers Static Assets version only contains its own files, and every build
 * renames the hashed /market/s/* chunks. Tabs left open on the previous release,
 * and the previous HTML shell that some edges keep serving for a minute or two
 * after `wrangler versions deploy`, then ask the new version for chunks it does
 * not have: 404, "Failed to fetch dynamically imported module", blank page.
 *
 * Each upload therefore also contains the chunks of every release that stopped
 * being the newest one less than `--hours` ago, and never fewer than the last
 * `--keep` releases however old they are: a site published twenty times a day
 * carries a day of releases, a site published once a week still carries its
 * predecessor. market/release-chunks.json records which files each release owns
 * and when it was uploaded, newest first; the next deploy reads it from the live
 * site. A release listed without an upload time (a manifest written before times
 * were recorded) counts as uploaded now, so the change cannot drop anything
 * early. The time recorded is the upload, and a version takes traffic only at
 * the promote step, so a promote that waits after its upload spends part of the
 * window of the release before it. When the live site has no manifest at all,
 * the chunk list is crawled from the live shell (/market/app) and the chunks it
 * imports.
 *
 * MAX_RELEASES and MAX_CARRY_FILES bound one upload; a bound drops the oldest
 * carried releases first and the run prints how many releases and files went.
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const MANIFEST = 'market/release-chunks.json';
const CHUNK_DIR = 'market/s';
const CONCURRENCY = 8;
const HOUR_MS = 3600000;
/** How many releases are always carried, and how long one is carried after it stops being newest. */
const DEFAULT_KEEP = 2;
const DEFAULT_HOURS = 24;
// Cloudflare caps a Workers Static Assets version at 20,000 files (docs/WEB_HOST.md), a budget
// the carry shares with every other file of the site. A release is ~224 files today, so 22
// publishes in one day carry at most ~5,000 of them: the file bound bites first, at about 35
// releases, and both bounds stay far under the 20,000.
export const MAX_RELEASES = 60;
export const MAX_CARRY_FILES = 8000;

/** Files under <dist>/market/s, as paths relative to that directory. */
export function listChunks(dist) {
  const root = path.join(dist, CHUNK_DIR);
  if (!fs.existsSync(root)) return [];
  const out = [];
  const walk = (dir, prefix) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
      if (entry.isDirectory()) walk(path.join(dir, entry.name), rel);
      else if (entry.isFile()) out.push(rel);
    }
  };
  walk(root, '');
  return out.sort();
}

const CHUNK_FILE = '([A-Za-z0-9_$~-][A-Za-z0-9_$~.-]*\\.(?:js|css|woff2?|ttf|png|jpe?g|webp|svg|gif|wasm))';
// The shell uses /market/s/x.js, chunks import siblings as ./x.js, and
// __vite__mapDeps lists "s/x.js" (relative to the /market/ base).
const REF_RE = new RegExp(`(?:/market/s/|["'\`(]s/|["'\`(]\\./)${CHUNK_FILE}`, 'g');

/** Chunk file names referenced by a shell or chunk body. */
export function chunkRefs(text) {
  const refs = new Set();
  for (const match of String(text || '').matchAll(REF_RE)) refs.add(match[1]);
  return [...refs];
}

/** A manifest upload time in ms, or `fallback` when it is missing or unreadable. */
function timeMs(value, fallback) {
  if (value instanceof Date) return value.getTime();
  if (typeof value === 'number' && Number.isFinite(value)) return value;
  const parsed = typeof value === 'string' ? Date.parse(value) : NaN;
  return Number.isFinite(parsed) ? parsed : fallback;
}

/**
 * Which files to carry. `previous` is the live manifest's release list (newest
 * first), each row `{release, files, uploadedAt}`.
 *
 * A release is carried until `hours` after it stopped being the newest release. It
 * stopped when the release that superseded it was uploaded, so the row above it
 * gives the time, and the newest row — superseded by the release being planned —
 * counts as superseded at `now`. A row with no usable `uploadedAt` counts as
 * uploaded at `now`, so a manifest written without times drops nothing early; the
 * resolved time is what the next manifest records. The first `keep` rows are
 * carried whatever their age, and `maxReleases` / `maxCarryFiles` bound the upload:
 * hitting one stops the carry there, so the oldest go first, and `dropped` says how
 * many releases and files went and which bound did it.
 */
export function planCarry(own, previous, {
  keep = DEFAULT_KEEP,
  hours = DEFAULT_HOURS,
  now = new Date(),
  maxReleases = MAX_RELEASES,
  maxCarryFiles = MAX_CARRY_FILES,
} = {}) {
  const at = timeMs(now, Date.now());
  const rows = previous || [];
  const uploaded = rows.map((row) => timeMs(row.uploadedAt, at));
  const ownSet = new Set(own);
  const windowMs = Math.max(0, hours) * HOUR_MS;
  const minimum = Math.max(0, Math.trunc(keep));
  // A row stopped being the newest when the row that superseded it was uploaded; the
  // newest of them is superseded by the release being planned, at `now`.
  const wanted = rows
    .map((row, i) => ({ row, uploadedAt: uploaded[i], retiredAt: i ? uploaded[i - 1] : at }))
    .filter(({ retiredAt }, i) => i < minimum || retiredAt + windowMs > at);

  const kept = [];
  const carry = new Set();
  let why = '';
  for (const entry of wanted) {
    if (kept.length >= maxReleases) {
      why = `at most ${maxReleases} carried releases`;
      break;
    }
    const fresh = (entry.row.files || []).filter((file) => !ownSet.has(file) && !carry.has(file));
    if (carry.size + fresh.length > maxCarryFiles) {
      why = `at most ${maxCarryFiles} carried files`;
      break;
    }
    kept.push({
      release: entry.row.release,
      files: entry.row.files || [],
      uploadedAt: new Date(entry.uploadedAt).toISOString(),
    });
    for (const file of fresh) carry.add(file);
  }

  const droppedFiles = new Set();
  for (const { row } of wanted.slice(kept.length)) {
    for (const file of row.files || []) if (!ownSet.has(file) && !carry.has(file)) droppedFiles.add(file);
  }
  return {
    kept,
    carry: [...carry].sort(),
    dropped: { releases: wanted.length - kept.length, files: droppedFiles.size, why },
  };
}

function validReleases(manifest) {
  if (!manifest || manifest.version !== 1 || !Array.isArray(manifest.releases)) return null;
  return manifest.releases
    .filter((row) => row && typeof row.release === 'string' && Array.isArray(row.files))
    .map((row) => ({
      release: row.release,
      files: row.files.filter((file) => typeof file === 'string' && !file.includes('..')),
      uploadedAt: typeof row.uploadedAt === 'string' ? row.uploadedAt : null,
    }));
}

async function mapLimit(items, limit, fn) {
  const results = new Array(items.length);
  let next = 0;
  const worker = async () => {
    while (next < items.length) {
      const at = next;
      next += 1;
      results[at] = await fn(items[at]);
    }
  };
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, worker));
  return results;
}

/**
 * GET a live file. 404 is a normal answer (null); anything else that is not a
 * 200 throws, so a flaky origin fails the deploy instead of silently dropping
 * the safety net.
 */
async function fetchLive(fetchImpl, url) {
  const res = await fetchImpl(url, { headers: { 'cache-control': 'no-cache' } });
  if (res.status === 404) return null;
  if (!res.ok) throw new Error(`GET ${url}: HTTP ${res.status}`);
  return Buffer.from(await res.arrayBuffer());
}

/** First run: every chunk reachable from the live shell. */
async function crawlLive(fetchImpl, from) {
  const shell = await fetchLive(fetchImpl, `${from}/market/app`);
  if (!shell) throw new Error(`GET ${from}/market/app: 404 (no live shell to crawl)`);
  const found = new Map();
  let queue = chunkRefs(shell.toString('utf8'));
  while (queue.length) {
    const batch = queue.filter((file) => !found.has(file));
    queue = [];
    for (const file of batch) found.set(file, null);
    const bodies = await mapLimit(batch, CONCURRENCY, (file) => fetchLive(fetchImpl, `${from}/${CHUNK_DIR}/${file}`));
    batch.forEach((file, i) => {
      found.set(file, bodies[i]);
      if (bodies[i] && /\.(?:js|css)$/.test(file)) queue.push(...chunkRefs(bodies[i].toString('utf8')));
    });
  }
  const files = [...found.keys()].filter((file) => found.get(file)).sort();
  return { releases: [{ release: 'live', files }], bodies: found };
}

export async function carryReleaseChunks({
  dist, release, from = 'https://pokoin.com', keep = DEFAULT_KEEP, hours = DEFAULT_HOURS,
  now = new Date(), fetchImpl = fetch, log = console.log,
}) {
  if (!release) throw new Error('--release <id> is required (the origin/main sha being deployed)');
  const at = timeMs(now, Date.now());
  const own = listChunks(dist);
  if (!own.length) throw new Error(`${path.join(dist, CHUNK_DIR)} has no chunks; run scripts/build-web.sh first`);
  const base = from.replace(/\/+$/, '');

  let previous = null;
  let bodies = new Map();
  const live = await fetchLive(fetchImpl, `${base}/${MANIFEST}?t=${Date.now()}`);
  if (live) {
    try {
      previous = validReleases(JSON.parse(live.toString('utf8')));
    } catch (_) {
      previous = null;
    }
  }
  if (!previous) {
    log(`carry: no usable ${MANIFEST} on ${base}; crawling the live shell`);
    ({ releases: previous, bodies } = await crawlLive(fetchImpl, base));
  }

  // A redeploy of the same release must not push an older one out.
  previous = previous.filter((row) => row.release !== release);
  const { kept, carry, dropped } = planCarry(own, previous, { keep, hours, now: at });
  const missing = new Set();
  await mapLimit(carry, CONCURRENCY, async (file) => {
    const body = bodies.get(file) || await fetchLive(fetchImpl, `${base}/${CHUNK_DIR}/${file}`);
    if (!body) {
      missing.add(file);
      return;
    }
    const target = path.join(dist, CHUNK_DIR, file);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, body);
  });

  const uploadedAt = new Date(at).toISOString();
  const releases = [
    { release, files: own, uploadedAt },
    ...kept.map((row) => ({
      release: row.release,
      files: row.files.filter((file) => !missing.has(file)),
      uploadedAt: row.uploadedAt,
    })),
  ];
  const manifest = { version: 1, generated: uploadedAt, releases };
  fs.writeFileSync(path.join(dist, MANIFEST), `${JSON.stringify(manifest, null, 1)}\n`);

  const carried = carry.length - missing.size;
  log(`carry: ${own.length} own chunks, ${carried} carried from ${kept.map((row) => row.release).join(', ') || 'nothing'}`
    + (missing.size ? `, ${missing.size} no longer live (skipped)` : ''));
  if (dropped.releases || dropped.files) {
    log(`carry: dropped ${dropped.releases} releases and ${dropped.files} files, oldest first (${dropped.why})`);
  }
  return {
    own: own.length,
    carried,
    missing: [...missing].sort(),
    releases: releases.map((row) => row.release),
    dropped,
  };
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  const args = process.argv.slice(2);
  const arg = (name, fallback) => {
    const at = args.indexOf(`--${name}`);
    return at >= 0 ? args[at + 1] : fallback;
  };
  const numberArg = (name, fallback) => {
    const raw = arg(name, fallback);
    const value = Number(raw);
    if (!Number.isFinite(value) || value < 0) {
      console.error(`carry: --${name} is a number of releases or hours: ${raw}`);
      process.exit(1);
    }
    return value;
  };
  const dist = path.resolve(args.find((value, i) => !value.startsWith('--') && !String(args[i - 1] || '').startsWith('--')) || 'dist-web');
  carryReleaseChunks({
    dist,
    release: arg('release', ''),
    from: arg('from', 'https://pokoin.com'),
    keep: numberArg('keep', DEFAULT_KEEP),
    hours: numberArg('hours', DEFAULT_HOURS),
  }).catch((err) => {
    console.error(`carry: ${err.message}`);
    process.exit(1);
  });
}
