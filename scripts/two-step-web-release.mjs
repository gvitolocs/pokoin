#!/usr/bin/env node
/**
 * The two versions one pokoin-web build is uploaded as, and the wait between them.
 *
 *   node scripts/two-step-web-release.mjs check --dist <dir> --release <sha> [--origin <url>]
 *     [--allow-new-shell]
 *   node scripts/two-step-web-release.mjs swap --dist <dir> --to live|build
 *   node scripts/two-step-web-release.mjs wait --release <sha> [--origin <url>] [--started-at <epoch s>]
 *     [--min-wait-s 60] [--rounds 3] [--timeout-s 300] [--concurrency 16]
 *
 * `wrangler versions deploy` promotes a version at once, and for about a minute some edge
 * locations serve the new HTML shell while another request of the same page still reaches the
 * old version. That old version does not have the chunks the new shell names: 404, and the
 * visitor sees an error. Almost every file that went missing in that minute of a promote
 * belongs to the NEW release, so carrying the old chunks forward — what
 * scripts/carry-web-release-chunks.mjs does, for the other direction — does not help here.
 *
 * One build is therefore uploaded twice (scripts/publish-web.sh):
 *
 *   the final version  everything of the new build, exactly as before this change;
 *   the files version  the same files, but every HTML shell that names /market/s/* files is the
 *                      shell that is live now, taken from the live site by its public path.
 *
 * The files version adds no page and changes none: it only makes the new files answer before
 * anything can name them. `check` finds the shells (no name is hard-coded: it scans the HTML of
 * the build for /market/s/* references), fetches each live body, refuses the upload when a live
 * shell cannot be fetched or names a file the upload does not hold, and says whether the release
 * adds any /market/s file at all — when it adds none, the files version would add no file and
 * scripts/publish-web.sh uploads one version, as before. `swap` moves the two shell sets in and
 * out of the build directory, so the two uploads differ by nothing else. `wait` reads the live
 * release list, takes the files of the release that no other release owns, and asks the live site
 * for each of them until all of them answer 200 in three full rounds in a row, at least 60 seconds
 * after the files version was promoted, 16 requests at a time and every one with a cache-busting
 * query. It exits non-zero when 5 minutes pass without that, which leaves the files version live:
 * the old site plus the new files, so nothing is broken (docs/WEB_HOST.md).
 *
 * `--origin file://<dir>` reads that directory instead of making a request, for tests and an
 * offline run: the same stand-in as POKOIN_API_HEALTH_URL=file:// of
 * scripts/lib/require-api-synced.sh. The paths under it are the site's public paths.
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { MANIFEST, listChunks, mapLimit, validReleases } from './carry-web-release-chunks.mjs';

export const DEFAULT_ORIGIN = 'https://pokoin.com';
export const CHUNK_DIR = 'market/s';
/** Rounds in a row that must all answer 200 (`--rounds`). */
export const DEFAULT_ROUNDS = 3;
/** How long after the files promote the wait may end, in seconds (`--min-wait-s`). */
export const DEFAULT_MIN_WAIT_S = 60;
/** How long the wait may take before it gives up, in seconds (`--timeout-s`). */
export const DEFAULT_TIMEOUT_S = 300;
/** Requests of one round in flight (`--concurrency`). */
export const DEFAULT_CONCURRENCY = 16;
/** Pause between two rounds, so a round is a real second look and not a burst. */
export const ROUND_PAUSE_MS = 2000;

const LIVE_SUFFIX = '-live-shells';
const BUILD_SUFFIX = '-build-shells';
const HTML = /\.html?$/i;
// A shell names its chunks by absolute path; `?v=` and `#` end the name.
const NAMED_CHUNK = /\/market\/s\/([A-Za-z0-9_$~-][A-Za-z0-9_$~.-]*)/g;
// An inline <script> with nothing between the name and its `>`: Cloudflare's beacon has no attributes.
const BARE_SCRIPT = /<script\s*>([\s\S]*?)<\/script\s*>/gi;
const CF_BEACON_MARK = '__CF$cv$params';
const NUMBER = /^[0-9]{1,5}$/;

const randomToken = () => Math.random().toString(36).slice(2, 10);
const printable = (value) => String(value ?? '').replace(/[\u0000-\u001f\u007f-\u009f]/g, '');

/** Every file under `dir`, as paths relative to it, sorted. */
function walkFiles(dir) {
  if (!fs.existsSync(dir)) return [];
  const out = [];
  const walk = (at, prefix) => {
    for (const entry of fs.readdirSync(at, { withFileTypes: true })) {
      const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
      if (entry.isDirectory()) walk(path.join(at, entry.name), rel);
      else if (entry.isFile()) out.push(rel);
    }
  };
  walk(dir, '');
  return out.sort();
}

/**
 * The public path a file of the build is served at: Workers Static Assets with
 * `html_handling: auto-trailing-slash` answers `/x/y` from `x/y.html` and `/x/` from
 * `x/index.html`, which is how `/market/app` and `/` reach the two shells today.
 */
export function publicPathOf(rel) {
  const posix = String(rel).split(path.sep).join('/');
  if (posix === 'index.html') return '/';
  if (posix.endsWith('/index.html')) return `/${posix.slice(0, -'index.html'.length)}`;
  if (posix.endsWith('.html')) return `/${posix.slice(0, -'.html'.length)}`;
  return `/${posix}`;
}

/** The /market/s/* file names an HTML body references, sorted and without duplicates. */
export function namedChunks(text) {
  const names = new Set();
  for (const match of String(text || '').matchAll(NAMED_CHUNK)) names.add(match[1]);
  return [...names].sort();
}

/**
 * The HTML files of `dist` that name /market/s/* files, as `{file, publicPath, refs}` in path
 * order. These are the shells: while one of them is being replaced, the other requests of the same
 * page can still reach a version that does not hold the files it names.
 */
export function findShells(dist) {
  return walkFiles(dist)
    .filter((rel) => HTML.test(rel))
    .map((rel) => {
      const refs = namedChunks(fs.readFileSync(path.join(dist, rel), 'utf8'));
      return refs.length ? { file: rel, publicPath: publicPathOf(rel), refs } : null;
    })
    .filter(Boolean);
}

/** A GET that reads like the edge will: 404 is the answer null, anything else not 200 throws. */
async function fetchLive(fetchImpl, url) {
  const res = await fetchImpl(url, { headers: { 'cache-control': 'no-cache' } });
  if (res.status === 404) return null;
  if (!res.ok) throw new Error(`GET ${url}: HTTP ${res.status}`);
  return Buffer.from(await res.arrayBuffer());
}

/**
 * A fetch for `origin` that also reads a `file://<dir>` stand-in of the live site, so
 * scripts/publish-web-two-step.test.sh needs no network. A path below the directory is answered by
 * the file of that name, the way Static Assets resolves one: `/x` is the file `x`, else `x.html`,
 * else `x/index.html`. A path above the directory or not there is a 404. Anything else is fetch.
 */
export function makeFetch(origin) {
  const url = String(origin);
  if (!url.startsWith('file://')) return fetch;
  const root = path.resolve(fileURLToPath(new URL(url)));
  const answer = (status, body) => ({
    status,
    ok: status >= 200 && status < 300,
    arrayBuffer: async () => new Uint8Array(body).buffer,
  });
  const inside = (at) => at === root || at.startsWith(root + path.sep);
  const readable = (at) => inside(at) && fs.existsSync(at) && fs.statSync(at).isFile();
  return async (request) => {
    let at = '';
    try {
      at = path.resolve(decodeURIComponent(new URL(request).pathname));
    } catch (_) {
      return answer(404, new ArrayBuffer(0));
    }
    if (!inside(at)) return answer(404, new ArrayBuffer(0));
    if (!readable(at) && fs.existsSync(at) && fs.statSync(at).isDirectory()) at = path.join(at, 'index.html');
    if (!readable(at)) at = `${at}.html`;
    if (!readable(at)) return answer(404, new ArrayBuffer(0));
    const body = fs.readFileSync(at);
    return answer(200, body.buffer.slice(body.byteOffset, body.byteOffset + body.byteLength));
  };
}

/** The live release list, newest first, or null when the live site has no usable one. */
export async function liveReleaseRows(fetchImpl, origin, token = randomToken()) {
  let body;
  try {
    body = await fetchLive(fetchImpl, `${origin}/${MANIFEST}?cb=${token}`);
  } catch (_) {
    return null;
  }
  if (!body) return null;
  try {
    return validReleases(JSON.parse(body.toString('utf8')));
  } catch (_) {
    return null;
  }
}

/** The files of `own` no row of `rows` lists, i.e. the files of a release the live site lacks. */
export function newFilesOf(own, rows) {
  const live = new Set();
  for (const row of rows || []) for (const file of row.files || []) live.add(file);
  return [...new Set(own)].filter((file) => !live.has(file));
}

/** The build's own /market/s files: the row scripts/carry-web-release-chunks.mjs wrote for it. */
export function ownFiles(dist, release) {
  const at = path.join(dist, MANIFEST);
  if (!fs.existsSync(at)) {
    throw new Error(`${at} is not there: run scripts/carry-web-release-chunks.mjs --release ${printable(release)} first`);
  }
  let rows;
  try {
    rows = validReleases(JSON.parse(fs.readFileSync(at, 'utf8')));
  } catch (_) {
    throw new Error(`${at} is not a release list this build wrote`);
  }
  const row = (rows || []).find((entry) => entry.release === release);
  if (!row) {
    throw new Error(`${at} lists no release ${printable(release)}: it was not written by this build`);
  }
  return row.files;
}

/**
 * Cloudflare's own script, which the edge adds to every HTML answer of the site just before
 * `</body>` (docs/WEB_HOST.md, "The `window.__CF$cv$params` CSP violation"): an inline `<script>`
 * with no attributes whose text names `__CF$cv$params`, with a value that differs in every answer.
 * It is in no version's files, so a live shell read from the site carries one thing the build cannot
 * have. Returns `{html, removed}` with that element gone; anything that is not exactly one such
 * script stops the publish, because guessing which of two is the beacon would put an unknown page in
 * the files version. `at` names the page in the message.
 */
export function stripCloudflareBeacon(html, at = 'the live page') {
  const text = String(html);
  const bare = [...text.matchAll(BARE_SCRIPT)];
  const beacons = bare.filter((one) => one[1].includes(CF_BEACON_MARK));
  if (!beacons.length) return { html: text, removed: 0 };
  if (beacons.length > 1) {
    throw new Error(`${at} carries ${beacons.length} inline scripts naming ${CF_BEACON_MARK}, so which of them `
      + 'is the beacon the edge adds cannot be told apart, and the files version would serve one of them');
  }
  const one = beacons[0];
  if (one[1].includes(`/${CHUNK_DIR}/`)) {
    throw new Error(`${at} names a /${CHUNK_DIR}/ file inside the inline script that carries ${CF_BEACON_MARK}, `
      + 'so that script is not only the edge beacon and is not removed');
  }
  return { html: text.slice(0, one.index) + text.slice(one.index + one[0].length), removed: 1 };
}

/**
 * Decide the files version and put the live shells where `swap` can reach them. An unusable live
 * shell stops the publish: the files version is the only thing standing between a promote and the
 * 404s of its first minute, so a build whose shells cannot be read is not uploaded half-prepared.
 * `--allow-new-shell` is the one exception, for a shell this release adds and the live site
 * therefore cannot have: that file keeps the build's shell and says so.
 */
export async function checkFilesVersion({
  dist, release, origin = DEFAULT_ORIGIN, fetchImpl = null, log = () => {},
  allowNewShell = false, token = randomToken,
}) {
  const base = String(origin).replace(/\/+$/, '');
  const get = fetchImpl || makeFetch(base);
  const liveDir = `${dist}${LIVE_SUFFIX}`;
  const shells = findShells(dist);
  const summary = { shells: shells.length, added: [], files: 'no', liveDir, newShells: [], held: [] };
  if (!shells.length) {
    log(`two-step: no HTML file of ${dist} names a file under /${CHUNK_DIR}, so the two versions would be the same build`);
    return summary;
  }
  log(`two-step: ${shells.length} HTML shell${shells.length === 1 ? '' : 's'} of ${dist} name files under /${CHUNK_DIR}: `
    + shells.map((shell) => `${shell.file} (${shell.publicPath})`).join(', '));

  const own = ownFiles(dist, release);
  const liveRows = await liveReleaseRows(get, base, token());
  if (!liveRows) log(`two-step: the live site gave no usable ${MANIFEST}, so every file of the release counts as new`);
  summary.added = newFilesOf(own, liveRows || []);
  if (!summary.added.length) {
    log(`two-step: every file under /${CHUNK_DIR} that main ${printable(release)} owns is already live, `
      + 'so a files version would add no file');
    return summary;
  }
  log(`two-step: main ${printable(release)} adds ${summary.added.length} file`
    + `${summary.added.length === 1 ? '' : 's'} under /${CHUNK_DIR} the live site does not have`);

  const upload = new Set(listChunks(dist));
  for (const shell of shells) {
    const url = `${base}${shell.publicPath}?cb=${token()}`;
    let body = null;
    try {
      body = await fetchLive(get, url);
    } catch (err) {
      throw new Error(`the live shell the files version needs for ${shell.file} is not readable (${err.message})`);
    }
    if (!body) {
      if (!allowNewShell) {
        throw new Error(`${url} answered 404: main ${printable(release)} adds the shell ${shell.file}, which the live `
          + 'site does not have, so no files version can be made for it. Re-run with POKOIN_WEB_ALLOW_NEW_SHELL=1 '
          + 'to keep this build\'s shell for it in the files version too (docs/WEB_HOST.md)');
      }
      log(`two-step: WARNING ${shell.file} has no live shell at ${shell.publicPath}: it is new in this release, so the `
        + "files version serves this build's copy of it");
      summary.newShells.push(shell.file);
      continue;
    }
    const stripped = stripCloudflareBeacon(body.toString('utf8'), `${shell.file} at ${shell.publicPath}`);
    if (stripped.removed) {
      log(`two-step: ${shell.file}: the live answer carries the Cloudflare beacon script; it is not kept`);
    }
    body = Buffer.from(stripped.html);
    const left = ['/cdn-cgi/', '__CF$'].filter((mark) => stripped.html.includes(mark));
    if (left.length) {
      throw new Error(`the live shell of ${shell.file} (${shell.publicPath}) still names ${left.join(' and ')} `
        + 'after the beacon script, so it asks the edge for something this build does not hold');
    }
    const named = namedChunks(stripped.html);
    if (!named.length) {
      throw new Error(`${url} names no file under /${CHUNK_DIR}, so it is not the shell this site serves for ${shell.file}`);
    }
    const missing = named.filter((file) => !upload.has(file));
    if (missing.length) {
      throw new Error(`the live shell of ${shell.file} (${shell.publicPath}) names `
        + missing.slice(0, 5).map((file) => `/${CHUNK_DIR}/${file}`).join(', ')
        + (missing.length > 5 ? ` and ${missing.length - 5} more` : '')
        + ' — files this upload does not hold');
    }
    if (body.equals(fs.readFileSync(path.join(dist, shell.file)))) {
      log(`two-step: ${shell.file} is the shell the live site serves at ${shell.publicPath} already`);
      continue;
    }
    fs.mkdirSync(liveDir, { recursive: true });
    const target = path.join(liveDir, shell.file);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, body);
    summary.held.push(shell.file);
    log(`two-step: ${shell.file} <- ${shell.publicPath} (names ${named.length} file`
      + `${named.length === 1 ? '' : 's'} under /${CHUNK_DIR}, all in the upload)`);
  }
  if (!summary.held.length) {
    log('two-step: every shell of the build is what the live site serves, so the files version would be this build');
    return summary;
  }
  summary.files = 'yes';
  return summary;
}

/**
 * Put the fetched live shells into the build (`--to live`) or the build's own shells back
 * (`--to build`). Only the stored files move, so the two uploads hold the same tree but for them.
 */
export function swapShells({ dist, to, log = () => {} }) {
  const liveDir = `${dist}${LIVE_SUFFIX}`;
  const buildDir = `${dist}${BUILD_SUFFIX}`;
  if (to !== 'live' && to !== 'build') throw new Error(`--to is live or build, got ${printable(to)}`);
  const from = to === 'live' ? liveDir : buildDir;
  const files = walkFiles(from);
  if (!files.length) {
    throw new Error(to === 'live'
      ? `${from} holds no shell: run node scripts/two-step-web-release.mjs check --dist ${dist} --release <sha> first`
      : `${from} holds no shell to put back`);
  }
  for (const rel of files) {
    const target = path.join(dist, rel);
    if (to === 'live') {
      if (!fs.existsSync(target)) throw new Error(`${target} is not in the build any more`);
      const backup = path.join(buildDir, rel);
      fs.mkdirSync(path.dirname(backup), { recursive: true });
      fs.copyFileSync(target, backup);
    } else if (!fs.existsSync(target)) {
      throw new Error(`${target} is not in the build any more`);
    }
    fs.copyFileSync(path.join(from, rel), target);
  }
  log(`swap: ${dist}: ${files.length} shell file${files.length === 1 ? '' : 's'} (${files.join(', ')}) `
    + (to === 'live' ? `now the live copies, the build's in ${buildDir}` : 'back to the build copies'));
  return files;
}

/**
 * The wait between the two promotes. `startedAt` is when the files version was promoted, in
 * milliseconds; the wait ends when every file of `files` answered 200 in `rounds` rounds in a row
 * and `minWaitMs` has passed since then, and gives up at `deadlineAt`. Every request carries a
 * cache-busting query and at most `concurrency` of one round are in flight.
 * Returns `{ok, rounds, files, failed, waitedMs, why}`.
 */
export async function waitForNewFiles({
  files, origin = DEFAULT_ORIGIN, startedAt = Date.now(), fetchImpl = fetch, now = () => Date.now(),
  sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms)), rounds = DEFAULT_ROUNDS,
  minWaitMs = DEFAULT_MIN_WAIT_S * 1000, timeoutMs = DEFAULT_TIMEOUT_S * 1000, deadlineAt = 0,
  pauseMs = ROUND_PAUSE_MS, concurrency = DEFAULT_CONCURRENCY, token = randomToken, log = () => {},
}) {
  const base = String(origin).replace(/\/+$/, '');
  const list = [...new Set(files || [])].sort();
  const began = now();
  const deadline = deadlineAt || Math.max(began, startedAt + timeoutMs);
  const cb = token();
  let done = 0;
  let streak = 0;
  let failed = [];
  for (;;) {
    done += 1;
    const roundCb = `${cb}-${done}`;
    const bad = [];
    await mapLimit(list, concurrency, async (file) => {
      let status = 0;
      try {
        const res = await fetchImpl(`${base}/${CHUNK_DIR}/${file}?cb=${roundCb}`, { headers: { 'cache-control': 'no-cache' } });
        status = res.status;
      } catch (err) {
        log(`wait: ${printable(file)}: ${err.message}`);
      }
      if (status !== 200) bad.push(`${printable(file)} (${status === 0 ? 'no answer' : status})`);
    });
    const waited = Math.round((now() - startedAt) / 1000);
    if (bad.length) {
      streak = 0;
      failed = bad.sort();
      log(`wait: round ${done}: ${list.length - bad.length} of ${list.length} new files answered 200, ${bad.length} `
        + `did not: ${bad.slice(0, 5).join(', ')}${bad.length > 5 ? `, +${bad.length - 5} more` : ''} `
        + `(${waited} s after the files version was promoted)`);
    } else {
      streak += 1;
      failed = [];
      log(`wait: round ${done}: all ${list.length} new file${list.length === 1 ? '' : 's'} answered 200 `
        + `(${streak} of ${rounds} in a row, ${waited} s after the files version was promoted)`);
    }
    if (streak >= rounds && now() - startedAt >= minWaitMs) {
      return { ok: true, rounds: done, files: list.length, failed: [], waitedMs: now() - startedAt };
    }
    if (now() + pauseMs > deadline) {
      const why = failed.length
        ? `${failed.length} file${failed.length === 1 ? '' : 's'} of the release never answered 200`
        : (streak < rounds
          ? `fewer than ${rounds} rounds in a row answered 200`
          : `the ${Math.round(minWaitMs / 1000)} s after the files version was promoted did not pass`);
      return { ok: false, rounds: done, files: list.length, failed, waitedMs: now() - startedAt, why };
    }
    await sleep(pauseMs);
  }
}

/**
 * The whole wait of one promote: read the live release list, take the files of `release` that no
 * other release owns, and poll them. The live list is the files version's own, so a row for the
 * release is also the proof that its files are being served; while no row is there the release is
 * still propagating and the round is spent on that read instead.
 */
export async function waitForRelease({
  release, origin = DEFAULT_ORIGIN, startedAt = Date.now(), fetchImpl = null, now = () => Date.now(),
  sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms)), rounds = DEFAULT_ROUNDS,
  minWaitMs = DEFAULT_MIN_WAIT_S * 1000, timeoutMs = DEFAULT_TIMEOUT_S * 1000,
  pauseMs = ROUND_PAUSE_MS, concurrency = DEFAULT_CONCURRENCY, log = () => {},
}) {
  const base = String(origin).replace(/\/+$/, '');
  const get = fetchImpl || makeFetch(base);
  const clock = now;
  const began = clock();
  const deadline = Math.max(began, startedAt + timeoutMs);
  const cb = randomToken();
  let files = null;
  let roundsDone = 0;
  while (files === null) {
    const rows = await liveReleaseRows(get, base, `${cb}-read-${roundsDone}`);
    const mine = (rows || []).find((row) => row.release === release);
    if (mine) {
      files = newFilesOf(mine.files, (rows || []).filter((row) => row.release !== release));
      log(`wait: the live ${MANIFEST} lists main ${printable(release)} with ${files.length} file`
        + `${files.length === 1 ? '' : 's'} no other release owns`);
      break;
    }
    if (clock() + pauseMs > deadline) {
      return {
        ok: false, rounds: roundsDone, files: 0, failed: [], waitedMs: clock() - startedAt,
        why: `the live ${MANIFEST} never listed main ${printable(release)}, so its files version is not being served yet`,
      };
    }
    log(`wait: the live ${MANIFEST} does not list main ${printable(release)} yet, so its files are not live yet`);
    roundsDone += 1;
    await sleep(pauseMs);
  }
  if (!files.length) log('wait: no file of the release is new, so the wait only runs out its floor');
  const out = await waitForNewFiles({
    files, origin: base, startedAt, fetchImpl: get, now: clock, sleep, rounds, minWaitMs,
    deadlineAt: deadline, pauseMs, concurrency, token: () => cb, log,
  });
  return { ...out, rounds: out.rounds + roundsDone };
}

function parseArgs(argv, allowed) {
  const flags = {};
  for (let i = 0; i < argv.length; i += 1) {
    const word = argv[i];
    const usage = `the options are ${allowed.map((one) => `--${one}`).join(', ')}`;
    if (!word.startsWith('--')) {
      console.error(`two-step: ${printable(word)} is not an option; ${usage}`);
      process.exit(2);
    }
    const name = word.slice(2, word.includes('=') ? word.indexOf('=') : undefined);
    if (!allowed.includes(name)) {
      console.error(`two-step: unknown option ${printable(word)}; ${usage}`);
      process.exit(2);
    }
    if (word.includes('=')) {
      flags[name] = word.slice(name.length + 3);
    } else if (name === 'allow-new-shell') {
      flags[name] = true;
    } else if (i + 1 >= argv.length) {
      console.error(`two-step: --${name} needs a value`);
      process.exit(2);
    } else {
      flags[name] = argv[i + 1];
      i += 1;
    }
  }
  return flags;
}

const count = (flags, name, fallback) => {
  if (flags[name] === undefined) return fallback;
  if (!NUMBER.test(String(flags[name]))) {
    console.error(`two-step: --${name} is a whole number, got ${printable(flags[name])}`);
    process.exit(2);
  }
  return Number(flags[name]);
};

const required = (flags, name) => {
  if (!flags[name]) {
    console.error(`two-step: --${name} is required`);
    process.exit(2);
  }
  return String(flags[name]);
};

async function main() {
  const argv = process.argv.slice(2);
  const command = argv[0];
  if (command === 'check') {
    const flags = parseArgs(argv.slice(1), ['dist', 'release', 'origin', 'allow-new-shell']);
    const summary = await checkFilesVersion({
      dist: path.resolve(required(flags, 'dist')),
      release: required(flags, 'release'),
      origin: flags.origin || process.env.POKOIN_WEB_ORIGIN || DEFAULT_ORIGIN,
      allowNewShell: flags['allow-new-shell'] === true || process.env.POKOIN_WEB_ALLOW_NEW_SHELL === '1',
      log: console.log,
    });
    console.log(`two-step: files-version ${summary.files}`);
    return 0;
  }
  if (command === 'swap') {
    const flags = parseArgs(argv.slice(1), ['dist', 'to']);
    swapShells({ dist: path.resolve(required(flags, 'dist')), to: required(flags, 'to'), log: console.log });
    return 0;
  }
  if (command === 'wait') {
    const flags = parseArgs(argv.slice(1),
      ['release', 'origin', 'started-at', 'min-wait-s', 'rounds', 'timeout-s', 'concurrency']);
    required(flags, 'release');
    const origin = flags.origin || process.env.POKOIN_WEB_ORIGIN || DEFAULT_ORIGIN;
    const startedRaw = flags['started-at'];
    const startedAt = startedRaw === undefined
      ? Date.now()
      : (/^[0-9]{1,12}$/.test(String(startedRaw)) ? Number(startedRaw) * 1000 : Date.parse(String(startedRaw)));
    if (!Number.isFinite(startedAt) || startedAt <= 0) {
      console.error(`two-step: --started-at is a UTC epoch second or an ISO time, got ${printable(startedRaw)}`);
      process.exit(2);
    }
    const rounds = count(flags, 'rounds', DEFAULT_ROUNDS);
    if (!rounds) {
      console.error('two-step: --rounds is at least 1');
      process.exit(2);
    }
    const out = await waitForRelease({
      release: String(flags.release),
      origin,
      startedAt,
      rounds,
      minWaitMs: count(flags, 'min-wait-s', DEFAULT_MIN_WAIT_S) * 1000,
      timeoutMs: count(flags, 'timeout-s', DEFAULT_TIMEOUT_S) * 1000,
      concurrency: count(flags, 'concurrency', DEFAULT_CONCURRENCY) || DEFAULT_CONCURRENCY,
      log: console.log,
    });
    if (out.ok) {
      console.log(`wait: every new file of main ${printable(flags.release)} answered 200 ${out.rounds} times over, `
        + `${Math.round(out.waitedMs / 1000)} s after the files version was promoted`);
      return 0;
    }
    console.error(`wait: stopped after ${Math.round(out.waitedMs / 1000)} s: ${out.why}`);
    return 1;
  }
  console.error('usage: node scripts/two-step-web-release.mjs check|swap|wait <options> (see the header)');
  return 2;
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  main().then((code) => {
    process.exitCode = code;
  }).catch((err) => {
    console.error(`two-step: ${err.message}`);
    process.exitCode = 1;
  });
}
