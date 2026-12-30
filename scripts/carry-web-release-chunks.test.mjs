import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import {
  MANIFEST, MAX_CARRY_FILES, MAX_RELEASES, carryReleaseChunks, planCarry,
} from './carry-web-release-chunks.mjs';

const HOUR = 3600000;
const DAY = 24 * HOUR;
// Every case passes its own current time: the carry window is measured against it.
const NOW = Date.parse('2026-12-30T12:00:00Z');
const iso = (ms) => new Date(ms).toISOString();
const row = (release, uploadedMs, files) => ({ release, uploadedAt: iso(uploadedMs), files });
const named = (rows) => rows.map((entry) => entry.release);
const SCRIPT = fileURLToPath(new URL('./carry-web-release-chunks.mjs', import.meta.url));

/** <dist>/market/s holding one file per name. */
function distWith(chunks) {
  const dist = fs.mkdtempSync(path.join(os.tmpdir(), 'pokoin-carry-'));
  fs.mkdirSync(path.join(dist, 'market', 's'), { recursive: true });
  for (const file of chunks) fs.writeFileSync(path.join(dist, 'market', 's', file), 'export const carried = 1;\n');
  return dist;
}

const answer = (text, status = 200) => ({
  status,
  ok: status >= 200 && status < 300,
  arrayBuffer: async () => new TextEncoder().encode(text).buffer,
});

const gone = () => ({ status: 404, ok: false, arrayBuffer: async () => new ArrayBuffer(0) });

/** A live site serving `listed` as its manifest, plus the shell and chunks a crawl reads. */
function liveSite(listed, { broken = [] } = {}) {
  const asks = [];
  const fetchImpl = async (url) => {
    asks.push(url);
    if (url.includes(`/${MANIFEST}`)) return listed === null ? gone() : answer(JSON.stringify(listed));
    if (url.endsWith('/market/app')) return answer('<script type="module" src="/market/s/app.js"></script>');
    const file = url.slice(url.lastIndexOf('/') + 1);
    if (broken.includes(file)) return answer('boom', 500);
    return answer('chunk body');
  };
  return { fetchImpl, asks };
}

// A release is carried until 24 h after it stopped being the newest release, and it stopped
// when the release that superseded it was uploaded: these stopped 1 h, 23 h and 25 h ago.
test('a release is carried until 24 hours after it stopped being the newest one', () => {
  const previous = [
    row('live', NOW - 1 * HOUR, ['a-live.js', 'shared.js']),
    row('retired-1h', NOW - 23 * HOUR, ['b-one-hour.js', 'shared.js']),
    row('retired-23h', NOW - 25 * HOUR, ['c-a-day.js']),
    row('retired-25h', NOW - 26 * HOUR, ['d-too-old.js']),
  ];
  const plan = planCarry([], previous, { now: NOW });
  assert.deepEqual(named(plan.kept), ['live', 'retired-1h', 'retired-23h']);
  assert.deepEqual(plan.carry, ['a-live.js', 'b-one-hour.js', 'c-a-day.js', 'shared.js']);
  // Out of the window is not a bound: nothing was dropped to keep the upload small.
  assert.deepEqual(plan.dropped, { releases: 0, files: 0, why: '' });
  // A recorded upload time survives into the rows the next manifest is written from.
  assert.deepEqual(plan.kept.map((entry) => entry.uploadedAt), previous.slice(0, 3).map((entry) => entry.uploadedAt));
});

test('the only previous release is still carried three days after it was uploaded', () => {
  const previous = [row('live', NOW - 3 * DAY, ['only.js'])];
  // hours: 0 closes the window completely, so only the `keep` minimum can carry this row.
  const plan = planCarry([], previous, { now: NOW, hours: 0 });
  assert.deepEqual(named(plan.kept), ['live']);
  assert.deepEqual(plan.carry, ['only.js']);
  assert.deepEqual(plan.aged, []);
  assert.deepEqual(plan.dropped, { releases: 0, files: 0, why: '' });
});

test('the last two releases are carried whatever their age', () => {
  const previous = [
    row('live', NOW - 3 * DAY, ['a.js']),
    row('retired-3-days-ago', NOW - 5 * DAY, ['b.js']),
    row('retired-4-days-later', NOW - 9 * DAY, ['c.js']),
  ];
  // The default minimum, and a window that would drop the second row on its age alone.
  const plan = planCarry([], previous, { now: NOW });
  assert.deepEqual(named(plan.kept), ['live', 'retired-3-days-ago']);
  assert.deepEqual(plan.carry, ['a.js', 'b.js']);
  assert.deepEqual(plan.dropped, { releases: 0, files: 0, why: '' });
});

// A row is replaced by the one above it, so a clock that ran ahead of this run cannot retire
// anything early — and the manifest records the time that was used instead of the future one.
test('an upload time later than now counts as now and is written back as now', () => {
  const previous = [
    row('live', NOW + 6 * HOUR, ['a.js']),
    row('below-it', NOW + 7 * HOUR, ['b.js']),
  ];
  const plan = planCarry([], previous, { now: NOW });
  assert.deepEqual(named(plan.kept), ['live', 'below-it']);
  assert.deepEqual(plan.kept.map((entry) => entry.uploadedAt), [iso(NOW), iso(NOW)]);
  assert.deepEqual(plan.aged, []);
});

// The rows are newest first, and a manifest whose times disagree with that order is still read
// as the newer of the two: the row below was the newest release until its own upload.
test('a time out of order does not retire a release before its own upload', () => {
  const previous = [
    row('live', NOW - 6 * HOUR, ['a.js']),
    row('uploaded-later', NOW - 2 * HOUR, ['b.js']),
  ];
  // A 3 h window: reading the row above naively would retire 'uploaded-later' six hours ago.
  const plan = planCarry([], previous, { now: NOW, hours: 3, keep: 0 });
  assert.deepEqual(named(plan.kept), ['live', 'uploaded-later']);
  assert.deepEqual(plan.carry, ['a.js', 'b.js']);
  assert.deepEqual(plan.aged, []);
});

test('thirty releases in one day are all carried', () => {
  const step = 48 * 60000; // 30 releases 48 min apart is the 24 h this site publishes over
  const previous = Array.from({ length: 30 }, (_, i) => (
    row(`r${i}`, NOW - (i + 1) * step, [`r${i}-a.js`, `r${i}-b.js`])
  ));
  const plan = planCarry([], previous, { now: NOW });
  assert.equal(named(plan.kept).length, 30);
  assert.equal(plan.kept[0].release, 'r0');
  assert.equal(plan.kept[29].release, 'r29');
  assert.equal(plan.carry.length, 60);
  assert.deepEqual(plan.dropped, { releases: 0, files: 0, why: '' });
});

test('the release bound drops the oldest carried releases', () => {
  const step = 20 * 60000; // every one of them is inside the window
  const previous = Array.from({ length: MAX_RELEASES + 10 }, (_, i) => row(`r${i}`, NOW - (i + 1) * step, [`r${i}.js`]));
  const plan = planCarry([], previous, { now: NOW });
  assert.equal(plan.kept.length, MAX_RELEASES);
  assert.deepEqual(plan.dropped, { releases: 10, files: 10, why: `at most ${MAX_RELEASES} carried releases` });
  assert.equal(plan.carry.length, MAX_RELEASES);
  assert.ok(plan.carry.includes('r0.js'));
  assert.ok(!plan.carry.includes('r69.js'));
});

test('the file bound drops the oldest releases before the upload grows past it', () => {
  const step = 20 * 60000;
  const perRelease = 200;
  const previous = Array.from({ length: MAX_RELEASES }, (_, i) => (
    row(`r${i}`, NOW - (i + 1) * step, Array.from({ length: perRelease }, (_, j) => `r${i}-${j}.js`))
  ));
  const plan = planCarry([], previous, { now: NOW });
  // A release that does not fit goes whole, and with it every older one: a manifest row never
  // lists files the upload does not hold.
  const fits = MAX_CARRY_FILES / perRelease;
  assert.equal(plan.kept.length, fits);
  assert.equal(plan.carry.length, MAX_CARRY_FILES);
  assert.deepEqual(plan.dropped, {
    releases: MAX_RELEASES - fits,
    files: (MAX_RELEASES - fits) * perRelease,
    why: `at most ${MAX_CARRY_FILES} carried files`,
  });
});

test('one carried release alone passes the file bound, and the run says so', () => {
  const previous = [
    row('live', NOW - 1 * HOUR, ['a.js', 'b.js', 'c.js']),
    row('second', NOW - 2 * HOUR, ['d.js']),
    row('third', NOW - 3 * HOUR, ['e.js']),
  ];
  // keep: 1 leaves only 'live' exempt, and 'live' needs three files where two are allowed.
  const plan = planCarry([], previous, { now: NOW, keep: 1, maxCarryFiles: 2 });
  assert.deepEqual(named(plan.kept), ['live']);
  assert.deepEqual(plan.carry, ['a.js', 'b.js', 'c.js']);
  assert.deepEqual(plan.over, { releases: 1, files: 3, maxCarryFiles: 2 });
  // The bound still works on the releases past the minimum.
  assert.deepEqual(plan.dropped, { releases: 2, files: 2, why: `at most 2 carried files` });
});

test('two carried releases pass the file bound together', () => {
  const previous = [
    row('live', NOW - 1 * HOUR, ['a.js', 'b.js', 'c.js']),
    row('second', NOW - 2 * HOUR, ['d.js', 'e.js']),
    row('third', NOW - 3 * HOUR, ['f.js']),
  ];
  // Each of the two fits under four files; together they do not, and both are carried anyway.
  const plan = planCarry([], previous, { now: NOW, maxCarryFiles: 4 });
  assert.deepEqual(named(plan.kept), ['live', 'second']);
  assert.deepEqual(plan.carry, ['a.js', 'b.js', 'c.js', 'd.js', 'e.js']);
  assert.deepEqual(plan.over, { releases: 2, files: 5, maxCarryFiles: 4 });
  assert.deepEqual(plan.dropped, { releases: 1, files: 1, why: `at most 4 carried files` });
});

test('neither bound drops a release of the carried minimum', () => {
  const step = 20 * 60000; // all three are inside the window, so only a bound can drop one
  const previous = [
    row('live', NOW - step, ['a.js']),
    row('second', NOW - 2 * step, ['b.js']),
    row('third', NOW - 3 * step, ['c.js']),
  ];
  const byReleases = planCarry([], previous, { now: NOW, maxReleases: 1 });
  assert.deepEqual(named(byReleases.kept), ['live', 'second']);
  assert.deepEqual(byReleases.carry, ['a.js', 'b.js']);
  assert.deepEqual(byReleases.dropped, { releases: 1, files: 1, why: `at most 1 carried releases` });
  assert.equal(byReleases.over, null);

  const byFiles = planCarry([], previous, { now: NOW, maxCarryFiles: 1 });
  assert.deepEqual(named(byFiles.kept), ['live', 'second']);
  assert.deepEqual(byFiles.dropped, { releases: 1, files: 1, why: `at most 1 carried files` });
});

test('a manifest without upload times carries everything and records this run as the time', () => {
  // The shape the script wrote before it recorded when a release was uploaded.
  const previous = [
    { release: 'a', files: ['a.js'] },
    { release: 'b', files: ['b.js', 'a.js'] },
    { release: 'c', files: ['c.js'] },
    { release: 'd', files: ['d.js'] },
  ];
  const plan = planCarry([], previous, { now: NOW });
  assert.deepEqual(named(plan.kept), ['a', 'b', 'c', 'd']);
  assert.deepEqual(plan.carry, ['a.js', 'b.js', 'c.js', 'd.js']);
  assert.deepEqual(plan.kept.map((entry) => entry.uploadedAt), [iso(NOW), iso(NOW), iso(NOW), iso(NOW)]);
  assert.deepEqual(plan.dropped, { releases: 0, files: 0, why: '' });
});

test('a chunk the new release owns is carried once and never beside itself', () => {
  const own = ['new-only.js', 'shared-with-new.js'];
  const previous = [
    row('a', NOW - 2 * HOUR, ['shared-with-new.js', 'a-only.js', 'in-both.js']),
    row('b', NOW - 3 * HOUR, ['shared-with-new.js', 'b-only.js', 'in-both.js']),
  ];
  const plan = planCarry(own, previous, { now: NOW });
  assert.deepEqual(plan.carry, ['a-only.js', 'b-only.js', 'in-both.js']);
  for (const file of own) assert.ok(!plan.carry.includes(file), file);
  assert.equal(new Set(plan.carry).size, plan.carry.length);
});

test('the written manifest keeps version 1 and records when each release was uploaded', async (t) => {
  const dist = distWith(['new.js']);
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  const live = { version: 1, releases: [row('old', NOW - 3 * HOUR, ['kept.js', 'gone.js'])] };
  const fetchImpl = async (url) => {
    if (url.includes(`/${MANIFEST}`)) return answer(JSON.stringify(live));
    if (url.endsWith('/market/s/kept.js')) return answer('chunk body');
    return gone();
  };
  const lines = [];
  const done = await carryReleaseChunks({
    dist, release: 'newa', from: 'https://pokoin.test', now: NOW, fetchImpl, log: (line) => lines.push(line),
  });

  const manifest = JSON.parse(fs.readFileSync(path.join(dist, MANIFEST), 'utf8'));
  assert.deepEqual(Object.keys(manifest), ['version', 'generated', 'releases']);
  assert.equal(manifest.version, 1);
  assert.deepEqual(named(manifest.releases), ['newa', 'old']);
  assert.deepEqual(manifest.releases[0], { release: 'newa', files: ['new.js'], uploadedAt: iso(NOW) });
  assert.deepEqual(manifest.releases[1], { release: 'old', files: ['kept.js'], uploadedAt: iso(NOW - 3 * HOUR) });
  assert.equal(fs.existsSync(path.join(dist, 'market', 's', 'kept.js')), true);
  assert.equal(fs.existsSync(path.join(dist, 'market', 's', 'gone.js')), false);

  // A file that cannot be downloaded from the live site is reported and skipped.
  assert.deepEqual(done.missing, ['gone.js']);
  assert.ok(lines.some((line) => line.includes('1 no longer live (skipped)')), lines.join('\n'));
});

test('the run prints how many releases and files a bound dropped, and why', async (t) => {
  const dist = distWith(['new.js']);
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  const step = 20 * 60000;
  const live = {
    version: 1,
    releases: Array.from({ length: MAX_RELEASES + 5 }, (_, i) => row(`r${i}`, NOW - (i + 1) * step, [`r${i}.js`])),
  };
  const fetchImpl = async (url) => (url.includes(`/${MANIFEST}`) ? answer(JSON.stringify(live)) : answer('chunk body'));
  const lines = [];
  const done = await carryReleaseChunks({
    dist, release: 'newa', from: 'https://pokoin.test', now: NOW, fetchImpl, log: (line) => lines.push(line),
  });

  assert.deepEqual(done.dropped, { releases: 5, files: 5, why: `at most ${MAX_RELEASES} carried releases` });
  assert.equal(done.releases.length, MAX_RELEASES + 1);
  assert.deepEqual(lines.filter((line) => line.includes('dropped')), [
    `carry: dropped 5 releases and 5 files older than the ${MAX_RELEASES} carried ones, oldest first `
    + `(at most ${MAX_RELEASES} carried releases)`,
  ]);
  // Everything else this run prints is about a bound it had to pass, and it passed none.
  assert.equal(lines.filter((line) => line.includes('carried anyway')).length, 0);
  assert.equal(lines.filter((line) => line.includes('window')).length, 0);
});

// The minimum is exempt from both bounds, and the run says so with the two numbers.
test('the run prints that it carried past the file bound to keep its minimum', async (t) => {
  const dist = distWith(['new.js']);
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  const listed = {
    version: 1,
    releases: [row('r0', NOW - HOUR, ['a.js', 'b.js']), row('r1', NOW - 2 * HOUR, ['c.js', 'd.js'])],
  };
  const lines = [];
  const { fetchImpl } = liveSite(listed);
  const done = await carryReleaseChunks({
    dist, release: 'newa', from: 'https://pokoin.test', now: NOW, maxCarryFiles: 3, fetchImpl, log: (line) => lines.push(line),
  });
  assert.deepEqual(done.releases, ['newa', 'r0', 'r1']);
  assert.equal(done.carried, 4);
  assert.equal(done.over.files, 4);
  assert.ok(lines.some((line) => line.includes('need 4 files, over the 3 bound; carried anyway')), lines.join('\n'));
});

// Names are read once and cleaned: the bound counts distinct real files and the list the next
// deploy reads holds no name this step could not write under market/s.
test('a release listing a file twice, or a name that cannot be one, is read as one plain file', async (t) => {
  const dist = distWith(['new.js']);
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  const listed = {
    version: 1,
    releases: [{
      release: 'old',
      uploadedAt: iso(NOW - HOUR),
      files: ['kept.js', 'kept.js', 'nested/kept.js', 'kept\\other.js', '', 'control\u0001.js', '../escape.js'],
    }],
  };
  const { fetchImpl, asks } = liveSite(listed);
  const done = await carryReleaseChunks({
    dist, release: 'newa', from: 'https://pokoin.test', now: NOW, maxCarryFiles: 1, fetchImpl, log: () => {},
  });
  const manifest = JSON.parse(fs.readFileSync(path.join(dist, MANIFEST), 'utf8'));
  assert.deepEqual(manifest.releases[1].files, ['kept.js']);
  assert.equal(done.carried, 1);
  assert.deepEqual(done.dropped, { releases: 0, files: 0, why: '' });
  assert.equal(asks.filter((url) => url.endsWith('/market/s/kept.js')).length, 1);
});

// A manifest longer than the read limit is a corrupt one, not a carry of thousands: the rows past
// the limit are neither carried nor counted as dropped.
test('rows past the read limit of a live manifest are ignored', async (t) => {
  const dist = distWith(['new.js']);
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  const READ_LIMIT = 500;
  const step = 2 * 60000; // 503 of them at two minutes apart is still one day of releases
  const listed = {
    version: 1,
    releases: Array.from({ length: READ_LIMIT + 3 }, (_, i) => row(`r${i}`, NOW - (i + 1) * step, [`r${i}.js`])),
  };
  const { fetchImpl } = liveSite(listed);
  const done = await carryReleaseChunks({
    dist, release: 'newa', from: 'https://pokoin.test', now: NOW, fetchImpl, log: () => {},
  });
  assert.equal(done.releases.length, MAX_RELEASES + 1);
  assert.deepEqual(done.dropped, {
    releases: READ_LIMIT - MAX_RELEASES,
    files: READ_LIMIT - MAX_RELEASES,
    why: `at most ${MAX_RELEASES} carried releases`,
  });
});

// A manifest that is there but lists nothing usable is as good as no manifest: only the crawl can
// still name the chunks the live site serves.
test('a release list with no rows falls back to crawling the live shell', async (t) => {
  const dist = distWith(['new.js']);
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  const lines = [];
  const { fetchImpl, asks } = liveSite({ version: 1, releases: [] });
  const done = await carryReleaseChunks({
    dist, release: 'newa', from: 'https://pokoin.test', now: NOW, fetchImpl, log: (line) => lines.push(line),
  });
  assert.ok(lines.some((line) => line.includes('(it lists no release); crawling the live shell')), lines.join('\n'));
  assert.ok(asks.some((url) => url.endsWith('/market/app')), asks.join(' '));
  assert.deepEqual(done.releases, ['newa', 'live']);
  assert.equal(done.carried, 1);
});

test('a release list whose rows are all refused falls back to crawling the live shell', async (t) => {
  const dist = distWith(['new.js']);
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  const lines = [];
  const listed = { version: 1, releases: [null, { release: 7, files: 'app.js' }, { release: 'no-files' }] };
  const { fetchImpl } = liveSite(listed);
  const done = await carryReleaseChunks({
    dist, release: 'newa', from: 'https://pokoin.test', now: NOW, fetchImpl, log: (line) => lines.push(line),
  });
  assert.ok(lines.some((line) => line.includes('(every row of it is unusable); crawling the live shell')), lines.join('\n'));
  assert.deepEqual(done.releases, ['newa', 'live']);
});

test('--keep and --hours reach the plan from a run', async (t) => {
  const dist = distWith(['new.js']);
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  const listed = {
    version: 1,
    releases: [row('r0', NOW - 2 * HOUR, ['a.js']), row('r1', NOW - 3 * HOUR, ['b.js'])],
  };
  const lines = [];
  const { fetchImpl } = liveSite(listed);
  const one = await carryReleaseChunks({
    dist, release: 'newa', from: 'https://pokoin.test', now: NOW, keep: 1, hours: 1, fetchImpl,
    log: (line) => lines.push(line),
  });
  // r1 stopped being the newest two hours ago, which a one-hour window and one kept release drop.
  assert.deepEqual(one.releases, ['newa', 'r0']);
  assert.equal(one.carried, 1);
  assert.ok(lines.some((line) => line.includes('past the 1 h window: r1 (2 h)')), lines.join('\n'));

  const two = await carryReleaseChunks({
    dist, release: 'newa', from: 'https://pokoin.test', now: NOW, keep: 2, hours: 1, fetchImpl, log: () => {},
  });
  assert.deepEqual(two.releases, ['newa', 'r0', 'r1']);
  assert.deepEqual(two.aged, []);
});

// Out of the window is reported by name and age, five of them at most, and is not a bound drop.
test('the run names the releases it left out because their time is over', async (t) => {
  const dist = distWith(['new.js']);
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  const listed = {
    version: 1,
    releases: [row('r0', NOW - 30 * 60000, ['a.js'])].concat(
      Array.from({ length: 8 }, (_, i) => row(`r${i + 1}`, NOW - (i + 2) * HOUR, [`r${i + 1}.js`])),
    ),
  };
  const lines = [];
  const { fetchImpl } = liveSite(listed);
  const done = await carryReleaseChunks({
    dist, release: 'newa', from: 'https://pokoin.test', now: NOW, keep: 2, hours: 1, fetchImpl,
    log: (line) => lines.push(line),
  });
  assert.deepEqual(done.releases, ['newa', 'r0', 'r1']);
  assert.deepEqual(done.dropped, { releases: 0, files: 0, why: '' });
  assert.deepEqual(lines.filter((line) => line.includes('window')), [
    'carry: 7 releases past the 1 h window: r2 (2 h), r3 (3 h), r4 (4 h), r5 (5 h), r6 (6 h), +2 older',
  ]);
});

test('a printed release name has its control characters removed', async (t) => {
  const dist = distWith(['new.js']);
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  const listed = { version: 1, releases: [row('ra\u001bve', NOW - HOUR, ['kept.js'])] };
  const lines = [];
  const { fetchImpl } = liveSite(listed);
  await carryReleaseChunks({
    dist, release: 'newa', from: 'https://pokoin.test', now: NOW, fetchImpl, log: (line) => lines.push(line),
  });
  const printed = lines.join('\n');
  assert.ok(!printed.includes('\u001b'), JSON.stringify(printed));
  assert.ok(printed.includes('carried from rave'), printed);
});

// A server error is not a missing file: the run fails, and the list is never written from it.
test('a chunk the live site answers with a server error stops the run before the list is written', async (t) => {
  const dist = distWith(['new.js']);
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  const { fetchImpl } = liveSite({ version: 1, releases: [row('old', NOW - HOUR, ['kept.js'])] }, { broken: ['kept.js'] });
  await assert.rejects(
    () => carryReleaseChunks({
      dist, release: 'newa', from: 'https://pokoin.test', now: NOW, fetchImpl, log: () => {},
    }),
    /HTTP 500/,
  );
  assert.equal(fs.existsSync(path.join(dist, MANIFEST)), false);
});

const cli = (args) => spawnSync(process.execPath, [SCRIPT, ...args], { encoding: 'utf8' });
// Nothing listens here, so a run that got as far as the live site would fail with a fetch error.
const DEAD = 'http://127.0.0.1:1';

test('--keep and --hours take one to four digits in either form, and nothing else', (t) => {
  const dist = fs.mkdtempSync(path.join(os.tmpdir(), 'pokoin-carry-cli-'));
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  for (const flag of ['--keep', '--hours']) {
    for (const bad of ['2.5', '-1', '12345', '0x2', 'two', ' 2', '', '10000']) {
      const joined = cli([dist, '--release', 'abc', '--from', DEAD, `${flag}=${bad}`]);
      assert.equal(joined.status, 2, `${flag}=${bad}: ${joined.stderr}`);
      assert.ok(joined.stderr.includes(`carry: ${flag} is 1 to 4 digits`), joined.stderr);
      const spaced = cli([dist, '--release', 'abc', '--from', DEAD, flag, bad]);
      assert.equal(spaced.status, 2, `${flag} ${bad}: ${spaced.stderr}`);
    }
    // A flag with no value after it is an empty one.
    const alone = cli([dist, '--release', 'abc', '--from', DEAD, flag]);
    assert.equal(alone.status, 2, `${flag} alone: ${alone.stderr}`);
  }
});

test('--keep= and --hours= are taken, and a run stops on the build rather than the network', (t) => {
  const dist = fs.mkdtempSync(path.join(os.tmpdir(), 'pokoin-carry-cli-'));
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  const out = cli([dist, '--release=abc', '--from', DEAD, '--keep=1', '--hours=24']);
  assert.equal(out.status, 1, out.stderr);
  assert.match(out.stderr, /has no chunks/);
});

// The folder is the one word that is not an option. A `--name=value` word carries its own value,
// so the word after it is still a folder and the build is not quietly read from dist-web.
test('the build folder is read after a --name=value option', (t) => {
  const dist = fs.mkdtempSync(path.join(os.tmpdir(), 'pokoin-carry-cli-'));
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  const out = cli(['--release=abc', '--keep=3', '--hours=12', dist]);
  assert.equal(out.status, 1, out.stderr);
  assert.ok(out.stderr.includes(path.join(dist, 'market', 's')), out.stderr);
  assert.ok(!out.stderr.includes('dist-web'), out.stderr);
});

test('the build folder is read before the options', (t) => {
  const dist = fs.mkdtempSync(path.join(os.tmpdir(), 'pokoin-carry-cli-'));
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  const out = cli([dist, '--keep=3', '--release=abc', '--from', DEAD]);
  assert.equal(out.status, 1, out.stderr);
  assert.ok(out.stderr.includes(path.join(dist, 'market', 's')), out.stderr);
  assert.ok(!out.stderr.includes('dist-web'), out.stderr);
});

test('an option this step does not have is refused', () => {
  for (const extra of [['--kepp=3'], ['--kepp', '3'], ['--verbose', 'x'], ['--']]) {
    const out = cli(['--release=abc', ...extra]);
    assert.equal(out.status, 2, extra.join(' ') + ': ' + out.stderr);
    assert.match(out.stderr, /unknown option/);
    // Refused before the build is read, and before anything is fetched.
    assert.ok(!out.stderr.includes('has no chunks'), out.stderr);
  }
});

test('a second build folder is refused', (t) => {
  const dist = fs.mkdtempSync(path.join(os.tmpdir(), 'pokoin-carry-cli-'));
  const other = fs.mkdtempSync(path.join(os.tmpdir(), 'pokoin-carry-cli-'));
  t.after(() => fs.rmSync(dist, { recursive: true, force: true }));
  t.after(() => fs.rmSync(other, { recursive: true, force: true }));
  for (const args of [[dist, other], [dist, '--release=abc', other], ['--keep=3', dist, other]]) {
    const out = cli(args);
    assert.equal(out.status, 2, args.join(' ') + ': ' + out.stderr);
    assert.match(out.stderr, /one build folder at most/);
    assert.ok(!out.stderr.includes('has no chunks'), out.stderr);
  }
});

