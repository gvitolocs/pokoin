import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { MANIFEST } from './carry-web-release-chunks.mjs';
import {
  CHUNK_DIR, DEFAULT_CONCURRENCY, ROUND_PAUSE_MS,
  checkFilesVersion, findShells, makeFetch, namedChunks, newFilesOf, ownFiles,
  publicPathOf, stripCloudflareBeacon, swapShells, waitForNewFiles, waitForRelease,
} from './two-step-web-release.mjs';

const SCRIPT = fileURLToPath(new URL('./two-step-web-release.mjs', import.meta.url));
const START = Date.parse('2026-12-30T12:00:00Z');
const iso = (ms) => new Date(ms).toISOString();

const answer = (text, status = 200) => ({
  status,
  ok: status >= 200 && status < 300,
  arrayBuffer: async () => new TextEncoder().encode(String(text)).buffer,
});
const gone = () => ({ status: 404, ok: false, arrayBuffer: async () => new ArrayBuffer(0) });
/** An HTML shell naming /market/s/* files, the way the build's do. */
const shell = (files) => `<!doctype html><title>Pokoin</title>`
  + files.map((file) => `<script type=module src=/${CHUNK_DIR}/${file}></script>`).join('');

function tempDir(t, prefix) {
  const at = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  t.after(() => fs.rmSync(at, { recursive: true, force: true }));
  return at;
}

/**
 * A build directory: `<dist>/market/s` holding `files` and the `carried` chunks of the older
 * releases the carry copied in, the HTML of `shells`, and `<dist>/market/release-chunks.json`
 * with a row for `release` listing `files`.
 */
function distWith(t, { files, carried = [], shells = {}, release = 'aaa111' }) {
  const dist = tempDir(t, 'pokoin-twostep-dist-');
  for (const [rel, body] of Object.entries(shells)) {
    const at = path.join(dist, rel);
    fs.mkdirSync(path.dirname(at), { recursive: true });
    fs.writeFileSync(at, typeof body === 'function' ? body(files) : body);
  }
  fs.mkdirSync(path.join(dist, CHUNK_DIR), { recursive: true });
  for (const file of [...files, ...carried]) fs.writeFileSync(path.join(dist, CHUNK_DIR, file), 'console.log(1);\n');
  fs.mkdirSync(path.dirname(path.join(dist, MANIFEST)), { recursive: true });
  fs.writeFileSync(path.join(dist, MANIFEST), JSON.stringify({
    version: 1,
    generated: iso(START),
    releases: [{ release, files, uploadedAt: iso(START) }],
  }));
  return dist;
}

/** A live site: `pages` by public path, plus a `manifest` release list. */
function liveSite({ pages = {}, manifest = null, broken = [] } = {}) {
  const asks = [];
  const fetchImpl = async (url) => {
    asks.push(url);
    const { pathname, searchParams } = new URL(url);
    const key = pathname.replace(/\/+$/, '') || '/';
    for (const [part, status] of Object.entries(broken)) if (key.includes(part)) return answer('boom', status);
    if (key.endsWith(`/${MANIFEST}`) || key === `/${MANIFEST}`) {
      if (!manifest) return gone();
      return answer(JSON.stringify({ version: 1, generated: iso(START), releases: manifest }));
    }
    const page = pages[key];
    if (page === undefined) return gone();
    if (typeof page === 'number') return answer('', page);
    if (typeof page === 'string') return answer(page);
    // A function of the cache-busting value: a live site that starts answering after a while.
    return answer(page(searchParams.get('cb')));
  };
  return { fetchImpl, asks };
}

const rows = (list) => list.map(([release, files]) => ({
  release, files, uploadedAt: iso(START),
}));

test('a build file is read at the public path Static Assets serves it at', () => {
  assert.equal(publicPathOf('index.html'), '/');
  assert.equal(publicPathOf('landing.html'), '/landing');
  assert.equal(publicPathOf(path.join('market', 'index.html')), '/market/');
  assert.equal(publicPathOf(path.join('market', 'app.html')), '/market/app');
  assert.equal(publicPathOf(path.join('features', 'a', 'index.html')), '/features/a/');
  assert.equal(publicPathOf('home/site.css'), '/home/site.css');
});

test('the shells are the HTML files naming /market/s files, whatever they are called', () => {
  const body = `<a href=/${CHUNK_DIR}/b.js></a><script src=/x/${CHUNK_DIR}/a.js></script>`
    + `<script src="./sibling.js"></script><script src=/${CHUNK_DIR}/b.js?v=2></script>`;
  assert.deepEqual(namedChunks(body), ['a.js', 'b.js']);
  assert.deepEqual(namedChunks('<script src=/home/app.js></script>'), []);
  assert.deepEqual(namedChunks(''), []);
});

/** What the edge adds just before `</body>` of every HTML answer of pokoin.com. */
const beacon = (r) => '<script>(function(){function c(){var b=a.length-1;return b}'
  + `var a=[1,2];window.__CF\$cv\$params={r:'${r}',t:'M7x'};c()})()</script>`;

test('the Cloudflare beacon script is the one thing that is removed, and only when there is one', () => {
  const page = `${shell(['a.js'])}<p>Pokoin</p>${beacon('9f00.1')}`;

  // With it: gone, byte for byte, and the rest of the page untouched.
  const one = stripCloudflareBeacon(page, '/');
  assert.equal(one.removed, 1);
  assert.equal(one.html, `${shell(['a.js'])}<p>Pokoin</p>`);

  // Without it: the same text back.
  const none = stripCloudflareBeacon(shell(['a.js', 'b.js']), '/');
  assert.equal(none.removed, 0);
  assert.equal(none.html, shell(['a.js', 'b.js']), 'a chunk tag has attributes, so it is not the beacon');

  // Two of them: which one the edge added is not decidable, so this stops.
  assert.throws(() => stripCloudflareBeacon(page + beacon('9f00.2'), '/'),
    (err) => err.message.includes('/ carries 2 inline scripts naming __CF$cv$params')
      && err.message.includes('cannot be told apart'));

  // A script that names a chunk as well is the page's own, not the edge's: that stops too.
  const mixed = `${shell(['a.js'])}<script>import('/market/s/a.js');window.__CF\$cv\$params={r:'1'}</script>`;
  assert.throws(() => stripCloudflareBeacon(mixed, '/market/app'),
    /\/market\/app names a \/market\/s\/ file inside the inline script that carries __CF\$cv\$params/);
});

test('findShells returns every HTML file of the build that names a chunk', (t) => {
  const dist = distWith(t, {
    files: ['a.js'],
    shells: {
      'index.html': shell(['a.js']),
      'market/app.html': shell(['a.js']),
      'market/set.html': shell(['a.js', 'a.js']),
      'working.html': 'nothing hashed here',
      'sitemap.xml': `<urlset><url>/${CHUNK_DIR}/a.js</url></urlset>`,
      'home/site.css': `/${CHUNK_DIR}/a.js`,
    },
  });
  assert.deepEqual(findShells(dist), [
    { file: 'index.html', publicPath: '/', refs: ['a.js'] },
    { file: 'market/app.html', publicPath: '/market/app', refs: ['a.js'] },
    { file: 'market/set.html', publicPath: '/market/set', refs: ['a.js'] },
  ]);
});

test('newFilesOf and ownFiles read the release out of the manifest the carry wrote', (t) => {
  assert.deepEqual(newFilesOf(['a.js', 'b.js', 'c.css'], rows([['old', ['b.js']], ['older', ['a.js']]])), ['c.css']);
  assert.deepEqual(newFilesOf(['a.js'], []), ['a.js']);
  assert.deepEqual(newFilesOf([], rows([['old', ['a.js']]])), []);

  const dist = distWith(t, { files: ['a.js', 'b.js'], shells: { 'index.html': shell(['a.js']) } });
  assert.deepEqual(ownFiles(dist, 'aaa111'), ['a.js', 'b.js']);
  assert.throws(() => ownFiles(dist, 'nope999'), /lists no release nope999/);
  fs.rmSync(path.join(dist, MANIFEST));
  assert.throws(() => ownFiles(dist, 'aaa111'), /run scripts\/carry-web-release-chunks\.mjs --release/);
  fs.writeFileSync(path.join(dist, MANIFEST), 'not json at all');
  assert.throws(() => ownFiles(dist, 'aaa111'), /is not a release list this build wrote/);
});

test('check keeps the live copies of the shells the build changed', async (t) => {
  const dist = distWith(t, {
    files: ['new-a.js', 'new-b.js', 'old-c.css'],
    // What scripts/carry-web-release-chunks.mjs copied in: the live shells still name these.
    carried: ['old-a.js'],
    shells: {
      'index.html': shell(['new-a.js', 'old-c.css']),
      'landing.html': shell(['new-a.js', 'old-c.css']),
      'market/app.html': shell(['new-a.js', 'new-b.js', 'old-c.css']),
    },
  });
  const live = liveSite({
    manifest: rows([['oldrel1', ['old-c.css', 'gone-d.js']]]),
    pages: {
      '/': shell(['old-a.js', 'old-c.css']),
      '/landing': shell(['new-a.js', 'old-c.css']),
      '/market/app': shell(['old-a.js', 'old-c.css']),
    },
  });
  const notes = [];
  const out = await checkFilesVersion({
    dist, release: 'aaa111', origin: 'https://pokoin.test', fetchImpl: live.fetchImpl, log: (line) => notes.push(line),
  });
  assert.equal(out.files, 'yes');
  // landing.html is what the live site already serves, so only the two changed ones are stored.
  assert.deepEqual(out.held, ['index.html', 'market/app.html']);
  assert.deepEqual(out.newShells, []);
  assert.deepEqual(out.added, ['new-a.js', 'new-b.js']);
  assert.deepEqual(fs.readdirSync(`${dist}-live-shells`).sort(), ['index.html', 'market']);
  assert.equal(fs.readFileSync(path.join(dist, 'index.html'), 'utf8'), shell(['new-a.js', 'old-c.css']));
  assert.equal(fs.readFileSync(path.join(`${dist}-live-shells`, 'index.html'), 'utf8'), shell(['old-a.js', 'old-c.css']));
  assert.ok(notes.some((line) => line.includes('landing.html is the shell the live site serves at /landing already')));
  // Every read of the live site is cache-busted, and no two requests share one value.
  assert.equal(new Set(live.asks).size, live.asks.length);
  assert.ok(live.asks.every((url) => /[?&]cb=/.test(url)), live.asks.join(' '));
});

test('check says no files version when there is nothing new, or no shell, or nothing to change', async (t) => {
  const notes = [];
  const log = (line) => notes.push(line);
  const origin = 'https://pokoin.test';

  // Every file of the release is already live.
  const same = distWith(t, { files: ['a.js'], shells: { 'index.html': shell(['a.js']) } });
  const liveFiles = liveSite({ manifest: rows([['old', ['a.js']]]), pages: { '/': shell(['other.js']) } });
  const outSame = await checkFilesVersion({ dist: same, release: 'aaa111', origin, fetchImpl: liveFiles.fetchImpl, log });
  assert.equal(outSame.files, 'no');
  assert.deepEqual(outSame.added, []);
  assert.ok(notes.some((line) => line.includes('would add no file')), notes.join('\n'));
  assert.deepEqual(liveFiles.asks.filter((url) => !url.includes(MANIFEST)), [], 'no shell is read when nothing is new');

  // No HTML of the build names a chunk.
  notes.length = 0;
  const plain = distWith(t, { files: ['a.js'], shells: { 'index.html': '<title>plain</title>' } });
  const outPlain = await checkFilesVersion({ dist: plain, release: 'aaa111', origin, fetchImpl: liveSite({}).fetchImpl, log });
  assert.equal(outPlain.files, 'no');
  assert.ok(notes.some((line) => line.includes('no HTML file')), notes.join('\n'));

  // The build's shells are exactly what the live site serves.
  notes.length = 0;
  const unchanged = distWith(t, { files: ['a.js'], shells: { 'index.html': shell(['a.js']) } });
  const liveSame = liveSite({ manifest: rows([['old', ['other.js']]]), pages: { '/': shell(['a.js']) } });
  const outSameShell = await checkFilesVersion({
    dist: unchanged, release: 'aaa111', origin, fetchImpl: liveSame.fetchImpl, log,
  });
  assert.equal(outSameShell.files, 'no');
  assert.deepEqual(outSameShell.held, []);
  assert.ok(notes.some((line) => line.includes('would be this build')), notes.join('\n'));
});

test('a live shell that cannot be read stops the publish', async (t) => {
  const dist = distWith(t, { files: ['new-a.js'], shells: { 'index.html': shell(['new-a.js']) } });
  const origin = 'https://pokoin.test';

  const missing = liveSite({ manifest: rows([['old', ['other.js']]]), pages: {} });
  await assert.rejects(
    () => checkFilesVersion({ dist, release: 'aaa111', origin, fetchImpl: missing.fetchImpl }),
    (err) => err.message.includes('answered 404')
      && err.message.includes('POKOIN_WEB_ALLOW_NEW_SHELL=1')
      && err.message.includes('docs/WEB_HOST.md'),
  );

  const brokenSite = liveSite({ manifest: rows([['old', ['other.js']]]), pages: { '/': shell(['x.js']) }, broken: { '/': 500 } });
  await assert.rejects(
    () => checkFilesVersion({ dist, release: 'aaa111', origin, fetchImpl: brokenSite.fetchImpl }),
    /is not readable \(GET .*: HTTP 500\)/,
  );

  // A live shell naming a file this upload does not hold is refused too, by name.
  const ghost = liveSite({ manifest: rows([['old', ['other.js']]]), pages: { '/': shell(['ghost.js', 'phantom.js']) } });
  await assert.rejects(
    () => checkFilesVersion({ dist, release: 'aaa111', origin, fetchImpl: ghost.fetchImpl }),
    /names \/market\/s\/ghost\.js, \/market\/s\/phantom\.js — files this upload does not hold/,
  );

  // A live body that names no chunk is not a shell of this site.
  const plain = liveSite({ manifest: rows([['old', ['other.js']]]), pages: { '/': '<title>plain</title>' } });
  await assert.rejects(
    () => checkFilesVersion({ dist, release: 'aaa111', origin, fetchImpl: plain.fetchImpl }),
    /names no file under \/market\/s, so it is not the shell/,
  );
});

test('the beacon script the live answer carries never reaches the files version', async (t) => {
  const dist = distWith(t, {
    files: ['new-a.js'],
    carried: ['old-a.js'],
    shells: {
      'index.html': shell(['new-a.js']),
      'market/app.html': shell(['new-a.js', 'old-a.js']),
    },
  });
  const origin = 'https://pokoin.test';
  // `/` is the build's own shell with the edge script added, so it is already served; `/market/app`
  // really differs, and the copy that is kept has to be the live page without that script.
  const live = liveSite({
    manifest: rows([['oldrel', ['old-a.js']]]),
    pages: {
      '/': shell(['new-a.js']) + beacon('9f00.1'),
      '/market/app': shell(['old-a.js']) + beacon('9f00.2'),
    },
  });
  const notes = [];
  const out = await checkFilesVersion({
    dist, release: 'aaa111', origin, fetchImpl: live.fetchImpl, log: (line) => notes.push(line),
  });
  assert.equal(out.files, 'yes');
  assert.deepEqual(out.held, ['market/app.html']);
  assert.ok(notes.some((line) => line.includes('index.html is the shell the live site serves at / already')), notes.join('\n'));
  assert.equal(fs.readFileSync(`${dist}-live-shells/market/app.html`, 'utf8'), shell(['old-a.js']));
  assert.ok(notes.some((line) => line.includes('the live answer carries the Cloudflare beacon script')), notes.join('\n'));

  // Two of them, or any other edge markup left behind, stops the upload.
  const twice = distWith(t, { files: ['new-a.js'], carried: ['old-a.js'], shells: { 'index.html': shell(['new-a.js']) } });
  const twoBeacons = liveSite({
    manifest: rows([['oldrel', ['old-a.js']]]),
    pages: { '/': shell(['old-a.js']) + beacon('1') + beacon('2') },
  });
  await assert.rejects(
    () => checkFilesVersion({ dist: twice, release: 'aaa111', origin, fetchImpl: twoBeacons.fetchImpl }),
    (err) => err.message.includes('index.html at / carries 2 inline scripts naming __CF$cv$params'),
  );
  const cgi = liveSite({
    manifest: rows([['oldrel', ['old-a.js']]]),
    pages: { '/': `${shell(['old-a.js'])}<script src="/cdn-cgi/rum" defer></script>` },
  });
  await assert.rejects(
    () => checkFilesVersion({ dist: twice, release: 'aaa111', origin, fetchImpl: cgi.fetchImpl }),
    /still names \/cdn-cgi\/ after the beacon script/,
  );
});

test('--allow-new-shell keeps the build shell of a page the live site lacks', async (t) => {
  const dist = distWith(t, {
    files: ['new-a.js'],
    carried: ['old.js'],
    shells: { 'index.html': shell(['new-a.js']), 'market/new-page.html': shell(['new-a.js']) },
  });
  const live = liveSite({ manifest: rows([['old', ['other.js']]]), pages: { '/': shell(['old.js']) } });
  const notes = [];
  const out = await checkFilesVersion({
    dist, release: 'aaa111', origin: 'https://pokoin.test', fetchImpl: live.fetchImpl,
    allowNewShell: true, log: (line) => notes.push(line),
  });
  assert.equal(out.files, 'yes');
  assert.deepEqual(out.newShells, ['market/new-page.html']);
  assert.deepEqual(out.held, ['index.html']);
  assert.ok(!fs.existsSync(`${dist}-live-shells/market`));
  assert.ok(notes.some((line) => line.startsWith('two-step: WARNING market/new-page.html has no live shell')), notes.join('\n'));
});

test('a live site with no usable manifest counts every file of the release as new', async (t) => {
  const dist = distWith(t, {
    files: ['new-a.js', 'new-b.js'],
    carried: ['old.js'],
    shells: { 'index.html': shell(['new-a.js']) },
  });
  const live = liveSite({ manifest: null, pages: { '/': shell(['old.js']) } });
  const notes = [];
  const out = await checkFilesVersion({
    dist, release: 'aaa111', origin: 'https://pokoin.test', fetchImpl: live.fetchImpl, log: (line) => notes.push(line),
  });
  assert.deepEqual(out.added, ['new-a.js', 'new-b.js']);
  assert.equal(out.files, 'yes');
  assert.ok(notes.some((line) => line.includes('no usable market/release-chunks.json')), notes.join('\n'));
});

test('swap puts the live shells in and the build ones back, byte for byte', async (t) => {
  const buildIndex = shell(['new-a.js']);
  const dist = distWith(t, {
    files: ['new-a.js'],
    carried: ['old.js'],
    shells: { 'index.html': buildIndex, 'market/app.html': shell(['new-a.js']) },
  });
  const live = liveSite({
    manifest: rows([['old', ['other.js']]]),
    pages: { '/': shell(['old.js']), '/market/app': shell(['old.js']) },
  });
  await checkFilesVersion({ dist, release: 'aaa111', origin: 'https://pokoin.test', fetchImpl: live.fetchImpl });

  const moved = swapShells({ dist, to: 'live' });
  assert.deepEqual(moved, ['index.html', 'market/app.html']);
  assert.equal(fs.readFileSync(path.join(dist, 'index.html'), 'utf8'), shell(['old.js']));
  assert.equal(fs.readFileSync(path.join(dist, 'market/app.html'), 'utf8'), shell(['old.js']));
  assert.equal(fs.readFileSync(path.join(`${dist}-build-shells`, 'index.html'), 'utf8'), buildIndex);
  // Nothing but the shells moves: the files stay the build's own plus the carried ones.
  assert.deepEqual(fs.readdirSync(path.join(dist, CHUNK_DIR)), ['new-a.js', 'old.js']);

  swapShells({ dist, to: 'build' });
  assert.equal(fs.readFileSync(path.join(dist, 'index.html'), 'utf8'), buildIndex);
  assert.equal(fs.readFileSync(path.join(dist, 'market/app.html'), 'utf8'), buildIndex);

  assert.throws(() => swapShells({ dist, to: 'sideways' }), /--to is live or build, got sideways/);
  fs.rmSync(`${dist}-live-shells`, { recursive: true, force: true });
  assert.throws(() => swapShells({ dist, to: 'live' }), /run node scripts\/two-step-web-release\.mjs check/);
});

test('swap refuses a build whose shell went away', (t) => {
  const dist = distWith(t, { files: ['a.js'], shells: { 'index.html': shell(['a.js']) } });
  fs.mkdirSync(`${dist}-live-shells`, { recursive: true });
  fs.writeFileSync(`${dist}-live-shells/index.html`, shell(['old.js']));
  fs.writeFileSync(`${dist}-live-shells/gone.html`, shell(['old.js']));
  assert.throws(() => swapShells({ dist, to: 'live' }), /gone\.html is not in the build any more/);
});

/** A clock and a sleep that move it, so the rounds are counted without waiting for them. */
function fakeClock(from = START) {
  let at = from;
  return { now: () => at, sleep: async (ms) => { at += ms; } };
}

test('the wait ends on three rounds in a row, and a 404 starts it over', async (t) => {
  const clock = fakeClock();
  const asks = [];
  // The second round finds one file missing; the streak restarts there.
  const fetchImpl = async (url) => {
    asks.push(url);
    const round = Number(new URL(url).searchParams.get('cb').split('-').pop());
    if (round === 2 && url.includes('b.js')) return gone();
    return answer('console.log(1);\n');
  };
  const out = await waitForNewFiles({
    files: ['b.js', 'a.js'], origin: 'https://pokoin.test', startedAt: START,
    fetchImpl, now: clock.now, sleep: clock.sleep, minWaitMs: 0, rounds: 3,
  });
  assert.equal(out.ok, true);
  assert.equal(out.rounds, 5, 'three clean rounds after the one that failed');
  assert.equal(out.files, 2);
  assert.equal(asks.length, 10);
  assert.equal(new Set(asks).size, asks.length, 'no request of a round repeats another one');
  assert.ok(asks.every((url) => url.startsWith('https://pokoin.test/market/s/') && /[?&]cb=/.test(url)));
  assert.deepEqual([...new Set(asks.map((url) => new URL(url).pathname.split('/').pop()))].sort(), ['a.js', 'b.js']);
});

test('the wait never ends before the minute after the files promote passed', async (t) => {
  const clock = fakeClock();
  const fetchImpl = async () => answer('console.log(1);\n');
  const out = await waitForNewFiles({
    files: ['a.js'], origin: 'https://pokoin.test', startedAt: START, fetchImpl,
    now: clock.now, sleep: clock.sleep, rounds: 3, minWaitMs: 60000, timeoutMs: 300000, pauseMs: ROUND_PAUSE_MS,
  });
  assert.equal(out.ok, true);
  // 31 rounds of two seconds, because the floor is what ended it and not the streak.
  assert.equal(out.rounds, 31);
  assert.equal(out.waitedMs, 60000);
});

test('the wait gives up on a file that never propagates, and says which', async (t) => {
  const clock = fakeClock();
  const fetchImpl = async (url) => (url.includes('a.js') ? answer('x') : gone());
  const out = await waitForNewFiles({
    files: ['a.js', 'b.js'], origin: 'https://pokoin.test', startedAt: START, fetchImpl,
    now: clock.now, sleep: clock.sleep, rounds: 3, minWaitMs: 0, timeoutMs: 10000,
  });
  assert.equal(out.ok, false);
  assert.deepEqual(out.failed, ['b.js (404)']);
  assert.match(out.why, /1 file of the release never answered 200/);
  assert.equal(out.rounds, 6, 'it stopped at the 10 s cap');
});

test('the wait asks for at most 16 files at a time and reads the live site, not its own tree', async (t) => {
  let inflight = 0;
  let peak = 0;
  const fetchImpl = async () => {
    inflight += 1;
    peak = Math.max(peak, inflight);
    await new Promise((resolve) => setTimeout(resolve, 0));
    inflight -= 1;
    return answer('x');
  };
  const files = Array.from({ length: 40 }, (unused, i) => `f${i}.js`);
  const clock = fakeClock();
  const out = await waitForNewFiles({
    files, origin: 'https://pokoin.test', startedAt: START, fetchImpl, now: clock.now, sleep: clock.sleep,
    rounds: 1, minWaitMs: 0,
  });
  assert.equal(out.ok, true);
  assert.equal(peak, DEFAULT_CONCURRENCY, `a round ran ${peak} requests at a time`);
});

test('a resumed wait is not expired by the minute of the first promote', async (t) => {
  const clock = fakeClock();
  const out = await waitForNewFiles({
    files: ['a.js'], origin: 'https://pokoin.test', startedAt: START - 400000,
    fetchImpl: async () => answer('x'), now: clock.now, sleep: clock.sleep, rounds: 1, minWaitMs: 0, timeoutMs: 300000,
  });
  assert.equal(out.ok, true, out.why);
});

test('the wait of a release reads the live list first and polls only what is new', async (t) => {
  const clock = fakeClock();
  const asks = [];
  const notes = [];
  let reads = 0;
  const fetchImpl = async (url) => {
    asks.push(url);
    if (url.includes(MANIFEST)) {
      reads += 1;
      // The files version is still propagating for the first two reads.
      if (reads < 3) return answer(JSON.stringify({ version: 1, releases: rows([['old', ['old.js']]]) }));
      return answer(JSON.stringify({ version: 1, releases: rows([['aaa111', ['new-a.js', 'old.js']], ['old', ['old.js']]]) }));
    }
    return answer('console.log(1);\n');
  };
  const out = await waitForRelease({
    release: 'aaa111', origin: 'https://pokoin.test/', startedAt: START, fetchImpl,
    now: clock.now, sleep: clock.sleep, rounds: 1, minWaitMs: 0, log: (line) => notes.push(line),
  });
  assert.equal(out.ok, true, out.why);
  assert.equal(out.rounds, 3, 'two reads of the list, then the round of the files');
  const read = asks.filter((url) => url.includes(MANIFEST));
  const polled = asks.filter((url) => !url.includes(MANIFEST));
  assert.equal(read.length, 3, 'the list is read again while the files version propagates');
  assert.equal(polled.length, 1);
  assert.match(polled[0], /^https:\/\/pokoin\.test\/market\/s\/new-a\.js\?cb=[a-z0-9]+-1$/);
  assert.ok(notes.some((line) => line.includes('lists main aaa111 with 1 file no other release owns')), notes.join('\n'));
});

test('a release that adds no new file still waits out its floor', async (t) => {
  const clock = fakeClock();
  const notes = [];
  const fetchImpl = async (url) => (url.includes(MANIFEST)
    ? answer(JSON.stringify({ version: 1, releases: rows([['aaa111', ['a.js']], ['old', ['a.js']]]) }))
    : answer('x'));
  const out = await waitForRelease({
    release: 'aaa111', origin: 'https://pokoin.test', startedAt: START, fetchImpl,
    now: clock.now, sleep: clock.sleep, rounds: 1, minWaitMs: 60000, log: (line) => notes.push(line),
  });
  assert.equal(out.ok, true);
  assert.equal(out.rounds, 31);
  assert.ok(notes.some((line) => line.includes('no file of the release is new')), notes.join('\n'));
});

test('a live site that never lists the release stops the wait', async (t) => {
  const clock = fakeClock();
  const out = await waitForRelease({
    release: 'aaa111', origin: 'https://pokoin.test', startedAt: START,
    fetchImpl: async () => gone(), now: clock.now, sleep: clock.sleep, timeoutMs: 10000,
  });
  assert.equal(out.ok, false);
  assert.match(out.why, /never listed main aaa111/);
});

test('makeFetch reads a file:// stand-in the way Static Assets resolves a path', async (t) => {
  assert.equal(makeFetch('https://pokoin.com'), fetch, 'an http origin is the real fetch');
  const root = tempDir(t, 'pokoin-twostep-live-');
  fs.writeFileSync(path.join(root, 'index.html'), shell(['a.js']));
  fs.writeFileSync(path.join(root, 'landing.html'), shell(['b.js']));
  fs.mkdirSync(path.join(root, 'market'), { recursive: true });
  fs.writeFileSync(path.join(root, 'market', 'index.html'), shell(['c.js']));
  const get = makeFetch(`file://${root}`);
  const read = async (url) => {
    const res = await get(url, { headers: { 'cache-control': 'no-cache' } });
    return { status: res.status, body: res.status === 200 ? Buffer.from(await res.arrayBuffer()).toString('utf8') : '' };
  };
  assert.deepEqual(await read(`file://${root}/?cb=1`), { status: 200, body: shell(['a.js']) });
  assert.deepEqual((await read(`file://${root}/landing?cb=1`)).body, shell(['b.js']));
  assert.deepEqual((await read(`file://${root}/market/?cb=1`)).body, shell(['c.js']));
  assert.equal((await read(`file://${root}/market`)).status, 200, 'a directory answers with its index');
  assert.equal((await read(`file://${root}/nope`)).status, 404);
  assert.equal((await read(`file://${root}/../etc/passwd`)).status, 404, 'a path above the stand-in is not readable');
  assert.equal((await read(`file://${root}/index.html/x`)).status, 404);
});

const cli = (args, env = {}) => spawnSync(process.execPath, [SCRIPT, ...args], { encoding: 'utf8', env: { ...process.env, ...env } });

test('the command line validates its arguments before reading anything', (t) => {
  const dist = distWith(t, { files: ['a.js'], shells: { 'index.html': shell(['a.js']) } });
  const cases = [
    [['check', '--dist', dist], /--release is required/],
    [['check', '--dist', dist, '--release', 'a', '--bogus', '1'], /unknown option --bogus/],
    [['check', '--dist', dist, '--release', 'a', 'extra'], /extra is not an option/],
    [['swap', '--dist', dist], /--to is required/],
    [['wait'], /--release is required/],
    [['wait', '--release', 'a', '--rounds', '0'], /--rounds is at least 1/],
    [['wait', '--release', 'a', '--min-wait-s', 'ten'], /--min-wait-s is a whole number/],
    [['wait', '--release', 'a', '--started-at', 'last tuesday'], /--started-at is a UTC epoch second/],
    [['wait', '--release', 'a', '--origin'], /--origin needs a value/],
    [['nonsense'], /usage: node scripts\/two-step-web-release\.mjs/],
  ];
  for (const [args, expected] of cases) {
    const run = cli(args);
    assert.equal(run.status, 2, `${args.join(' ')}: ${run.stderr}`);
    assert.match(run.stderr, expected, args.join(' '));
  }
});

test('check and wait run from the command line against a file:// stand-in', (t) => {
  const dist = distWith(t, {
    files: ['new-a.js', 'old.js'],
    shells: { 'index.html': shell(['new-a.js', 'old.js']) },
    release: 'bbb222',
  });
  const live = tempDir(t, 'pokoin-twostep-site-');
  fs.mkdirSync(path.join(live, CHUNK_DIR), { recursive: true });
  fs.writeFileSync(path.join(live, 'index.html'), shell(['old.js']));
  fs.writeFileSync(path.join(live, CHUNK_DIR, 'old.js'), 'console.log(1);\n');
  const manifest = (releases) => fs.writeFileSync(path.join(live, MANIFEST), JSON.stringify({
    version: 1, releases: releases.map(([release, files]) => ({ release, files, uploadedAt: iso(START) })),
  }));
  const origin = `file://${live}`;

  // Before the promote the live site is the previous release: check sees the new file and the old shell.
  manifest([['old', ['old.js']]]);
  const checked = cli(['check', '--dist', dist, '--release', 'bbb222', '--origin', origin]);
  assert.equal(checked.status, 0, checked.stderr);
  assert.match(checked.stdout, /two-step: files-version yes/);
  assert.match(checked.stdout, /index\.html <- \/ \(names 1 file under \/market\/s, all in the upload\)/);

  const swapped = cli(['swap', '--dist', dist, '--to', 'live']);
  assert.equal(swapped.status, 0, swapped.stderr);
  assert.match(swapped.stdout, /swap: .*: 1 shell file \(index\.html\) now the live copies/);
  cli(['swap', '--dist', dist, '--to', 'build']);
  assert.equal(fs.readFileSync(path.join(dist, 'index.html'), 'utf8'), shell(['new-a.js', 'old.js']));

  // The files version promoted: its files answer and its own list names the release. `wait` reads that.
  fs.writeFileSync(path.join(live, CHUNK_DIR, 'new-a.js'), 'console.log(2);\n');
  manifest([['bbb222', ['new-a.js', 'old.js']], ['old', ['old.js']]]);
  // POKOIN_WEB_ORIGIN is the seam scripts/publish-web.sh passes, and --origin wins over it.
  const waiting = cli(['wait', '--release', 'bbb222', '--origin', origin, '--rounds', '2', '--min-wait-s', '0'],
    { POKOIN_WEB_ORIGIN: 'https://pokoin.com' });
  assert.equal(waiting.status, 0, waiting.stderr);
  assert.match(waiting.stdout, /every new file of main bbb222 answered 200 2 times over/);

  const stopped = cli(['wait', '--release', 'ccc333', '--origin', origin, '--rounds', '1', '--min-wait-s', '0', '--timeout-s', '2']);
  assert.equal(stopped.status, 1);
  assert.match(stopped.stderr, /wait: stopped after \d+ s: the live market\/release-chunks\.json never listed main ccc333/);
});
