import assert from 'node:assert/strict';
import { test } from 'node:test';
import { codeFromHash, createDeviceSignIn, deviceSignInUrl, IDLE_MS, RETRY_FIRST_MS } from './device-sign-in.js';

const settle = async () => { for (let i = 0; i < 12; i += 1) await Promise.resolve(); };

/** A computer on a clock that only moves when the test says so. */
function desk(answers = {}) {
  let time = 1000;
  let id = 0;
  const timers = new Map();
  const calls = [];
  const states = [];
  const tokens = [];
  const reply = { start: [], poll: [], ...answers };
  const wait = [];
  const machine = createDeviceSignIn({
    now: () => time,
    setTimer: (fn, ms) => { timers.set(++id, { fn, at: time + ms }); return id; },
    clearTimer: (key) => timers.delete(key),
    onChange: (state) => states.push(state),
    onToken: answers.onToken || (async (token) => { tokens.push(token); }),
    post: async (name, body) => {
      calls.push([name, body]);
      if (wait.length) await wait.shift();
      const next = reply[name].length ? reply[name].shift() : null;
      if (next instanceof Error) throw next;
      if (next) return next;
      const n = calls.filter(([call]) => call === 'start').length;
      return name === 'start'
        ? { code: `code${n}`.padEnd(22, 'x'), secret: `secret${n}`.padEnd(43, 'y'), number: 10 + n, expiresInMs: 90000, pollMs: 2000 }
        : { state: 'pending' };
    },
  });
  async function pass(ms) {
    await settle();
    const end = time + ms;
    for (;;) {
      const due = [...timers].filter(([, t]) => t.at <= end).sort((a, b) => a[1].at - b[1].at)[0];
      if (!due) break;
      time = Math.max(time, due[1].at);
      timers.delete(due[0]);
      due[1].fn();
      await settle();
    }
    time = end;
    await settle();
  }
  const count = (name) => calls.filter(([call]) => call === name).length;
  return { machine, pass, calls, states, tokens, reply, wait, count, timers, state: () => machine.state() };
}

test('the address keeps the code in the fragment, and only a real code is read back', () => {
  const code = 'aB3_-'.padEnd(22, 'z');
  assert.equal(deviceSignInUrl(code), `https://pokoin.com/app/signin#${code}`);
  assert.equal(codeFromHash(new URL(deviceSignInUrl(code)).hash), code);
  for (const hash of ['', '#', '#short', `#${'a'.repeat(44)}`, `#${'a'.repeat(21)}/`, '#<img src=x onerror=1>abcdefgh']) {
    assert.equal(codeFromHash(hash), '');
  }
});

test('it shows a code, polls every two seconds and hands the token over once', async () => {
  const d = desk();
  d.machine.start();
  await settle();
  assert.equal(d.state().phase, 'ready');
  assert.equal(d.state().number, 11);
  await d.pass(6000);
  assert.equal(d.count('poll'), 3);
  d.reply.poll.push({ state: 'seen' }, { state: 'approved', customToken: 'tok' });
  await d.pass(2000);
  assert.equal(d.state().phase, 'seen');
  await d.pass(2000);
  assert.equal(d.state().phase, 'approved');
  await d.pass(600000);
  assert.deepEqual(d.tokens, ['tok']);
  assert.equal(d.count('poll'), 5);
  assert.equal(d.count('start'), 1);
});

test('the secret is sent with a poll and never shown in a state', async () => {
  const d = desk();
  d.machine.start();
  await d.pass(4000);
  const [, body] = d.calls.find(([name]) => name === 'poll');
  assert.match(body.secret, /^secret1/);
  assert.ok(!JSON.stringify(d.states).includes('secret1'));
});

test('a code that ran out is replaced, a refused one too, each with one shake', async () => {
  const d = desk();
  d.machine.start();
  await d.pass(91000);
  assert.equal(d.count('start'), 2);
  assert.equal(d.state().turned, 0);
  d.reply.poll.push({ state: 'refused' });
  await d.pass(3000);
  assert.equal(d.count('start'), 3);
  assert.equal(d.state().turned, 1);
  assert.equal(d.state().phase, 'ready');
});

test('a phone that looks late is waited for', async () => {
  const d = desk();
  d.machine.start();
  await d.pass(86000);
  d.reply.poll.push({ state: 'seen', expiresInMs: 45000 }, ...Array.from({ length: 19 }, () => ({ state: 'seen' })), { state: 'approved', customToken: 'late' });
  await d.pass(42000);
  assert.deepEqual(d.tokens, ['late']);
  assert.equal(d.count('start'), 1);
});

test('a hidden page asks for nothing, and looks at once when it is back', async () => {
  const d = desk();
  d.machine.start();
  await settle();
  d.machine.setVisible(false);
  await d.pass(60000);
  assert.equal(d.count('poll'), 0);
  d.machine.setVisible(true);
  await settle();
  assert.equal(d.count('poll'), 1);
  d.machine.setVisible(false);
  await d.pass(60000);
  d.machine.setVisible(true);
  await settle();
  assert.equal(d.count('start'), 2);
});

test('after five minutes without anybody it rests until a press', async () => {
  const d = desk();
  d.machine.start();
  await d.pass(IDLE_MS + 100000);
  assert.equal(d.state().phase, 'idle');
  const before = d.calls.length;
  await d.pass(3600000);
  assert.equal(d.calls.length, before);
  d.machine.press();
  await settle();
  assert.equal(d.state().phase, 'ready');
});

test('somebody at the computer keeps the codes coming', async () => {
  const d = desk();
  d.machine.start();
  for (let i = 0; i < 10; i += 1) { d.machine.touch(); await d.pass(60000); }
  assert.equal(d.state().phase, 'ready');
});

test('a slow answer never starts a second poll', async () => {
  const d = desk();
  d.machine.start();
  await settle();
  let open;
  d.wait.push(new Promise((resolve) => { open = resolve; }));
  await d.pass(30000);
  assert.equal(d.count('poll'), 1);
  open();
  await settle();
  await d.pass(2000);
  assert.equal(d.count('poll'), 2);
});

test('a start that fails waits twenty seconds, then longer', async () => {
  const d = desk();
  d.reply.start.push(new Error('429'), new Error('429'));
  d.machine.start();
  await settle();
  assert.equal(d.state().phase, 'failed');
  await d.pass(RETRY_FIRST_MS - 1);
  assert.equal(d.count('start'), 1);
  await d.pass(1);
  assert.equal(d.count('start'), 2);
  await d.pass(RETRY_FIRST_MS * 2 - 1);
  assert.equal(d.count('start'), 2);
  await d.pass(1);
  assert.equal(d.state().phase, 'ready');
});

test('a poll that fails keeps the code and asks more slowly', async () => {
  const d = desk();
  d.reply.poll.push(new Error('net'), new Error('net'));
  d.machine.start();
  await d.pass(2000);
  assert.equal(d.state().phase, 'ready');
  await d.pass(3999);
  assert.equal(d.count('poll'), 1);
  await d.pass(1);
  assert.equal(d.count('poll'), 2);
});

test('an answer that arrives after stop is dropped', async () => {
  const d = desk();
  d.machine.start();
  await settle();
  let open;
  d.wait.push(new Promise((resolve) => { open = resolve; }));
  d.reply.poll.push({ state: 'approved', customToken: 'late' });
  await d.pass(2000);
  d.machine.stop();
  open();
  await d.pass(600000);
  assert.deepEqual(d.tokens, []);
  assert.equal(d.state().phase, 'off');
  assert.equal(d.timers.size, 0);
});

test('a token that is not accepted leads to a new code', async () => {
  const d = desk({ onToken: async () => { throw new Error('no'); } });
  d.reply.poll.push({ state: 'approved', customToken: 'bad' });
  d.machine.start();
  await d.pass(2000);
  assert.equal(d.state().phase, 'ready');
  assert.equal(d.state().turned, 1);
  assert.equal(d.count('start'), 2);
});
