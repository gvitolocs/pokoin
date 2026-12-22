import assert from 'node:assert/strict';
import test from 'node:test';
import {
  ALARM_KEY,
  ALARM_SOURCE,
  buildAlarmPayload,
  buildSecretaryPayload,
  evaluateLandingSnapshot,
  evaluateMarketplaceSnapshot,
  nextAlarmTransition,
  sanitizeAlarmText,
} from '../../scripts/pokoin-marketplace-alarm.mjs';

test('evaluateMarketplaceSnapshot catches the Solid 2.0 Binder Jam crash even on HTTP 200', () => {
  const failures = evaluateMarketplaceSnapshot({
    status: 200,
    exceptions: ["TypeError: Cannot read properties of undefined (reading 'effect')"],
    consoleErrors: ['[REACTIVITY_HALTED]'],
    bodyText: 'POKOIN · PAGE ERROR\nSomething went wrong loading this page.\nBinder Jam',
    loadedImgs: 2,
  });
  assert.ok(failures.some((f) => f.includes('JS exception')));
  assert.ok(failures.some((f) => f.includes('reactivity halted')));
  assert.ok(failures.some((f) => f.includes('crash screen')));
  assert.ok(failures.some((f) => f.includes('loaded images')));
});

test('evaluateMarketplaceSnapshot passes a healthy hydrated marketplace', () => {
  const failures = evaluateMarketplaceSnapshot({
    status: 200,
    exceptions: [],
    consoleErrors: [],
    bodyText: 'Pokoin Marketplace New cards Best sellers',
    loadedImgs: 77,
  });
  assert.deepEqual(failures, []);
});

test('evaluateLandingSnapshot catches missing hero or uncaught JS error', () => {
  assert.deepEqual(
    evaluateLandingSnapshot({
      status: 200,
      exceptions: [],
      consoleErrors: [],
      bodyText: 'Your cards. All together. Shop cards Sell your collection',
    }),
    [],
  );
  const bad = evaluateLandingSnapshot({
    status: 200,
    exceptions: ["TypeError: Cannot read properties of undefined (reading 'effect')"],
    consoleErrors: ['[REACTIVITY_HALTED]'],
    bodyText: '',
  });
  assert.ok(bad.length >= 3);
});

test('nextAlarmTransition debounces 2 failures, reminds after 4h, and recovers with over', () => {
  const t0 = 1_700_000_000;
  // 1st failure: pending, no alarm, exit 0
  const r1 = nextAlarmTransition({}, { ok: false, detail: 'js err', nowS: t0, confirm: 2, remindS: 14400 });
  assert.equal(r1.action, 'none');
  assert.equal(r1.exitCode, 0);
  assert.equal(r1.state.status, 'up');
  assert.equal(r1.state.downStreak, 1);

  // 2nd consecutive failure: fault alarm + exit 1
  const r2 = nextAlarmTransition(r1.state, { ok: false, detail: 'js err', nowS: t0 + 180, confirm: 2, remindS: 14400 });
  assert.equal(r2.action, 'fault');
  assert.equal(r2.exitCode, 1);
  assert.equal(r2.state.status, 'down');

  // 3rd failure 3m later: still down, no spam alarm, exit 1
  const r3 = nextAlarmTransition(r2.state, { ok: false, detail: 'js err', nowS: t0 + 360, confirm: 2, remindS: 14400 });
  assert.equal(r3.action, 'none');
  assert.equal(r3.exitCode, 1);

  // Still down 4h later: reminder alarm
  const r4 = nextAlarmTransition(r3.state, { ok: false, detail: 'js err', nowS: t0 + 180 + 14400, confirm: 2, remindS: 14400 });
  assert.equal(r4.action, 'reminder');
  assert.equal(r4.exitCode, 1);

  // Recovery: over alarm + exit 0
  const r5 = nextAlarmTransition(r4.state, { ok: true, detail: '', nowS: t0 + 180 + 14600, confirm: 2, remindS: 14400 });
  assert.equal(r5.action, 'over');
  assert.equal(r5.exitCode, 0);
  assert.equal(r5.state.status, 'up');
  assert.equal(r5.state.downStreak, 0);
});

test('alarm and secretary payload builders match pokoin-ops contracts', () => {
  assert.equal(sanitizeAlarmText('!!bad\nline\ttext', 120), 'bad line text');
  const alarm = buildAlarmPayload({ kind: 'fault', title: '!Down\nnow', text: 'x'.repeat(1200) });
  assert.deepEqual(Object.keys(alarm).sort(), ['key', 'kind', 'source', 'text', 'title']);
  assert.equal(alarm.key, ALARM_KEY);
  assert.equal(alarm.source, ALARM_SOURCE);
  assert.ok(!alarm.title.startsWith('!'));
  assert.equal([...alarm.text].length, 1000);

  const sec = buildSecretaryPayload({ title: 'Down', body: 'Details', dedupKey: 'pokoin:marketplace:fault' });
  assert.deepEqual(Object.keys(sec).sort(), ['body', 'category', 'dedupKey', 'route', 'title']);
  assert.equal(sec.category, 'system');
  assert.equal(sec.route, '/server-health');
});
