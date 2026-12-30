import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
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

/** <dist>/market/s holding one file per name. */
function distWith(chunks) {
  const dist = fs.mkdtempSync(path.join(os.tmpdir(), 'pokoin-carry-'));
  fs.mkdirSync(path.join(dist, 'market', 's'), { recursive: true });
  for (const file of chunks) fs.writeFileSync(path.join(dist, 'market', 's', file), 'export const carried = 1;\n');
  return dist;
}

const answer = (text) => ({
  status: 200,
  ok: true,
  arrayBuffer: async () => new TextEncoder().encode(text).buffer,
});

const gone = () => ({ status: 404, ok: false, arrayBuffer: async () => new ArrayBuffer(0) });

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
  const plan = planCarry([], [row('live', NOW - 3 * DAY, ['only.js'])], { now: NOW });
  assert.deepEqual(named(plan.kept), ['live']);
  assert.deepEqual(plan.carry, ['only.js']);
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
    `carry: dropped 5 releases and 5 files, oldest first (at most ${MAX_RELEASES} carried releases)`,
  ]);
});
