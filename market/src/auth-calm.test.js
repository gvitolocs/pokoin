import assert from 'node:assert/strict';
import { test } from 'node:test';
import { isSlow, keepLight, REST_AFTER_MS } from './auth-calm.js';

test('one hiccup is not a slow computer, a steady crawl is', () => {
  assert.equal(isSlow(Array(30).fill(16.7)), false);
  assert.equal(isSlow([...Array(28).fill(16.7), 200, 180]), false);
  assert.equal(isSlow(Array(30).fill(33.4)), true);
  assert.equal(isSlow([90, 90, 90]), false, 'too few to say');
});

function fakeWindow(frameMs) {
  let now = 0;
  let id = 0;
  const jobs = new Map();
  const heard = new Map();
  const add = (fn, ms) => { jobs.set(++id, { fn, at: now + ms }); return id; };
  return {
    document: { hidden: false },
    setTimeout: add,
    clearTimeout: (key) => jobs.delete(key),
    requestAnimationFrame: (fn) => add(() => fn(now), frameMs),
    cancelAnimationFrame: (key) => jobs.delete(key),
    addEventListener: (name, fn) => heard.set(name, fn),
    removeEventListener: (name) => heard.delete(name),
    heard,
    jobs,
    pass(ms) {
      const end = now + ms;
      for (;;) {
        const due = [...jobs].filter(([, job]) => job.at <= end).sort((a, b) => a[1].at - b[1].at)[0];
        if (!due) break;
        now = due[1].at;
        jobs.delete(due[0]);
        due[1].fn();
      }
      now = end;
    },
  };
}

function fakeRoot() {
  const names = new Set();
  return { names, classList: { add: (name) => names.add(name), remove: (name) => names.delete(name) } };
}

test('a slow computer gets a still page, a quick one keeps moving', () => {
  for (const [frameMs, calm] of [[40, true], [16, false]]) {
    const win = fakeWindow(frameMs);
    const root = fakeRoot();
    keepLight(root, win);
    win.pass(5000);
    assert.equal(root.names.has('is-calm'), calm, `${frameMs} ms`);
  }
});

test('an untouched page rests, a touch wakes it, and leaving removes everything', () => {
  const win = fakeWindow(16);
  const root = fakeRoot();
  const stop = keepLight(root, win);
  win.pass(REST_AFTER_MS + 1);
  assert.ok(root.names.has('is-resting'));
  win.heard.get('pointermove')();
  assert.ok(!root.names.has('is-resting'));
  stop();
  assert.equal(win.heard.size, 0);
  assert.equal(win.jobs.size, 0);
});
