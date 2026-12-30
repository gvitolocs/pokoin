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
 * predecessor. The `--keep` releases are carried even past the bounds below; past
 * them the oldest go first. market/release-chunks.json records which files each
 * release owns and when it was uploaded, newest first; the next deploy reads it
 * from the live site, and reads at most MAX_MANIFEST_ROWS releases of it. A
 * release listed without an upload time (a manifest written before times were
 * recorded) counts as uploaded now, so the change cannot drop anything early. That
 * time is taken when this step starts, a few minutes before `wrangler versions
 * upload`, and a version takes traffic only at the promote step, so a promote that
 * waits after that time shortens the window of the release before it by the wait.
 * When the live site has no usable manifest (no file, an unreadable one, or one
 * that lists no release), the chunk list is crawled from the live shell
 * (/market/app) and the chunks it imports.
 *
 * MAX_RELEASES and MAX_CARRY_FILES bound the carry of the releases beyond the
 * `--keep` minimum; a bound drops the oldest of them first, and the run prints
 * how many releases and files went and what it carried past a bound.
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const MANIFEST = 'market/release-chunks.json';
const CHUNK_DIR = 'market/s';
const CONCURRENCY = 8;
const HOUR_MS = 3600000;
/** The newest releases, carried whatever their age and whatever the two bounds say (`--keep`). */
const DEFAULT_KEEP = 2;
/** How long a release is carried after it stopped being the newest one (`--hours`). */
const DEFAULT_HOURS = 24;
// Cloudflare caps a Workers Static Assets version at 20,000 files (docs/WEB_HOST.md), a budget
// the carry shares with every other file of the site. A release is ~224 files today, so 22
// publishes in one day carry at most ~5,000 of them: the file bound bites first, at about 35
// releases, and both bounds stay far under the 20,000. Neither one drops a `--keep` release.
export const MAX_RELEASES = 60;
export const MAX_CARRY_FILES = 8000;
/** What is read of a live manifest: a longer list is a corrupt one, not a carry of thousands. */
const MAX_MANIFEST_ROWS = 500;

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

const CONTROL_CHAR = /[\u0000-\u001f\u007f-\u009f]/;
const CONTROL_CHARS = /[\u0000-\u001f\u007f-\u009f]/g;

/** A manifest file name this step may write under <dist>/market/s. */
function carriable(file) {
  return typeof file === 'string' && file.length > 0 && !CONTROL_CHAR.test(file)
    && !file.includes('/') && !file.includes('\\') && !file.includes('..');
}

/** A release name with its control characters removed, for a log line. */
function printable(value) {
  return String(value ?? '').replace(CONTROL_CHARS, '');
}

/**
 * Which files to carry. `previous` is the live manifest's release list (newest
 * first), each row `{release, files, uploadedAt}`.
 *
 * A release is carried until `hours` after it stopped being the newest release. It
 * stopped when the release above it was uploaded — never before its own upload and
 * never after `now` — and the newest of them is superseded by the release being
 * planned, at `now`. A row with no usable `uploadedAt`, or one later than `now`,
 * counts as uploaded at `now`: a manifest written before times were recorded, or
 * one whose clock ran ahead, drops nothing early, and the time used is what the
 * next manifest records. The first `keep` rows are carried whatever their age and
 * whatever the bounds say. Beyond them `maxReleases` and `maxCarryFiles` stop the
 * carry at the first row that would pass one, so the oldest of them go first:
 * `dropped` counts them and names the bound, `aged` lists the rows left out by
 * their time and how far past they are, and `over` says the `keep` rows needed
 * more files than the file bound allows and were carried anyway.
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
  const uploaded = rows.map((row) => Math.min(timeMs(row.uploadedAt, at), at));
  const ownSet = new Set(own);
  const windowMs = Math.max(0, hours) * HOUR_MS;
  const minimum = Math.min(rows.length, Math.max(0, Math.trunc(keep)));
  const entries = rows.map((row, i) => ({
    row,
    uploadedAt: uploaded[i],
    retiredAt: Math.max(uploaded[i], i ? Math.min(at, uploaded[i - 1]) : at),
  }));

  const wanted = [];
  const aged = [];
  entries.forEach((entry, i) => {
    if (i < minimum || entry.retiredAt + windowMs > at) wanted.push(entry);
    else aged.push({ release: entry.row.release, hours: Math.round((at - entry.retiredAt) / HOUR_MS) });
  });

  const kept = [];
  const carry = new Set();
  let minimumFiles = 0;
  let why = '';
  for (const [i, entry] of wanted.entries()) {
    const fresh = (entry.row.files || []).filter((file) => !ownSet.has(file) && !carry.has(file));
    if (i >= minimum) {
      if (kept.length >= maxReleases) {
        why = `at most ${maxReleases} carried releases`;
        break;
      }
      if (carry.size + fresh.length > maxCarryFiles) {
        why = `at most ${maxCarryFiles} carried files`;
        break;
      }
    }
    kept.push({
      release: entry.row.release,
      files: entry.row.files || [],
      uploadedAt: new Date(entry.uploadedAt).toISOString(),
    });
    for (const file of fresh) carry.add(file);
    if (i < minimum) minimumFiles += fresh.length;
  }

  const droppedFiles = new Set();
  for (const { row } of wanted.slice(kept.length)) {
    for (const file of row.files || []) if (!ownSet.has(file) && !carry.has(file)) droppedFiles.add(file);
  }
  return {
    kept,
    carry: [...carry].sort(),
    dropped: { releases: wanted.length - kept.length, files: droppedFiles.size, why },
    aged,
    over: minimumFiles > maxCarryFiles ? { releases: minimum, files: minimumFiles, maxCarryFiles } : null,
  };
}

/**
 * The live manifest's release list, newest first, in the shape planCarry reads.
 * Null when the file is not a version 1 list at all. Names that cannot be a file
 * under market/s are refused and repeated names inside a release are dropped, so
 * the bounds count distinct real files; rows past MAX_MANIFEST_ROWS are ignored,
 * and only the rows read can be counted as dropped. Exported for
 * scripts/two-step-web-release.mjs, which reads the same file off the live site.
 */
export function validReleases(manifest) {
  if (!manifest || manifest.version !== 1 || !Array.isArray(manifest.releases)) return null;
  const out = [];
  for (const row of manifest.releases.slice(0, MAX_MANIFEST_ROWS)) {
    if (!row || typeof row.release !== 'string' || !Array.isArray(row.files)) continue;
    out.push({
      release: row.release,
      files: [...new Set(row.files.filter(carriable))],
      uploadedAt: typeof row.uploadedAt === 'string' ? row.uploadedAt : null,
    });
  }
  return out;
}

export async function mapLimit(items, limit, fn) {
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
  maxReleases = MAX_RELEASES, maxCarryFiles = MAX_CARRY_FILES,
  now = new Date(), fetchImpl = fetch, log = console.log,
}) {
  if (!release) throw new Error('--release <id> is required (the origin/main sha being deployed)');
  const at = timeMs(now, Date.now());
  const own = listChunks(dist);
  if (!own.length) throw new Error(`${path.join(dist, CHUNK_DIR)} has no chunks; run scripts/build-web.sh first`);
  const base = from.replace(/\/+$/, '');

  let previous = null;
  let bodies = new Map();
  let unusable = 'the live site did not answer it';
  const live = await fetchLive(fetchImpl, `${base}/${MANIFEST}?t=${Date.now()}`);
  if (live) {
    try {
      const listed = JSON.parse(live.toString('utf8'));
      unusable = 'it is not a version 1 release list';
      const rows = validReleases(listed);
      if (rows) {
        unusable = rows.length ? '' : (listed.releases.length ? 'every row of it is unusable' : 'it lists no release');
        previous = rows.length ? rows : null;
      }
    } catch (_) {
      previous = null;
      unusable = 'it is not JSON';
    }
  }
  if (!previous) {
    log(`carry: no usable ${MANIFEST} on ${base} (${unusable}); crawling the live shell`);
    ({ releases: previous, bodies } = await crawlLive(fetchImpl, base));
  }

  // A redeploy of the same release must not push an older one out.
  previous = previous.filter((row) => row.release !== release);
  const { kept, carry, dropped, aged, over } = planCarry(own, previous, {
    keep, hours, now: at, maxReleases, maxCarryFiles,
  });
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
  log(`carry: ${own.length} own chunks, ${carried} carried from ${kept.map((row) => printable(row.release)).join(', ') || 'nothing'}`
    + (missing.size ? `, ${missing.size} no longer live (skipped)` : ''));
  if (aged.length) {
    log(`carry: ${aged.length} release${aged.length === 1 ? '' : 's'} past the ${hours} h window: `
      + aged.slice(0, 5).map((entry) => `${printable(entry.release)} (${entry.hours} h)`).join(', ')
      + (aged.length > 5 ? `, +${aged.length - 5} older` : ''));
  }
  if (dropped.releases || dropped.files) {
    log(`carry: dropped ${dropped.releases} releases and ${dropped.files} files older than the `
      + `${kept.length} carried ones, oldest first (${dropped.why})`);
  }
  if (over) {
    log(`carry: the ${over.releases} releases carried whatever their age need ${over.files} files, `
      + `over the ${over.maxCarryFiles} bound; carried anyway`);
  }
  return {
    own: own.length,
    carried,
    missing: [...missing].sort(),
    releases: releases.map((row) => row.release),
    dropped,
    aged,
    over,
  };
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  const OPTIONS = ['release', 'from', 'keep', 'hours'];
  const args = process.argv.slice(2);
  /** The value of `--name value` or `--name=value`, or undefined when the flag is absent. */
  const option = (name) => {
    const eq = args.findIndex((value) => value.startsWith(`--${name}=`));
    if (eq >= 0) return args[eq].slice(name.length + 3);
    const at = args.indexOf(`--${name}`);
    if (at < 0) return undefined;
    return at + 1 < args.length ? args[at + 1] : '';
  };
  // A count of releases or hours, and nothing else: four digits at most, in either form.
  const countOption = (name, fallback) => {
    const raw = option(name);
    if (raw === undefined) return fallback;
    if (!/^[0-9]{1,4}$/.test(String(raw))) {
      console.error(`carry: --${name} is 1 to 4 digits, e.g. --${name} ${fallback} (got --${name}=${printable(String(raw))})`);
      process.exit(2);
    }
    return Number(raw);
  };
  // The build folder is the one word that is not an option. `--name=value` carries its own
  // value, so the word after it is a folder; the word after `--name value` is that value.
  const folders = [];
  for (let i = 0; i < args.length; i += 1) {
    const word = args[i];
    if (!word.startsWith('--')) {
      folders.push(word);
      continue;
    }
    const name = word.slice(2, word.includes('=') ? word.indexOf('=') : undefined);
    if (!OPTIONS.includes(name)) {
      console.error(`carry: unknown option ${printable(word)}; the options are `
        + OPTIONS.map((one) => `--${one} <${one === 'release' ? 'sha' : 'n'}>`).join(', '));
      process.exit(2);
    }
    if (!word.includes('=')) i += 1;
  }
  if (folders.length > 1) {
    console.error(`carry: one build folder at most, got ${folders.map((one) => printable(one)).join(' ')}`);
    process.exit(2);
  }
  const dist = path.resolve(folders[0] || 'dist-web');
  carryReleaseChunks({
    dist,
    release: option('release') ?? '',
    from: option('from') ?? 'https://pokoin.com',
    keep: countOption('keep', DEFAULT_KEEP),
    hours: countOption('hours', DEFAULT_HOURS),
  }).catch((err) => {
    console.error(`carry: ${err.message}`);
    process.exit(1);
  });
}
