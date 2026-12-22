#!/usr/bin/env node
/**
 * Pokoin Marketplace end-to-end availability & runtime crash alarm.
 *
 * Unlike HTTP-only /healthz monitors, this probe verifies:
 *   1. Public API & CDN JSON health (`api.pokoin.com/healthz`,
 *      `pokoin.com/api/marketplace-home?game=pokemon`, `cdn.pokoin.com/health`).
 *   2. Real headless Chrome hydration of `https://pokoin.com/marketplace` and
 *      `https://pokoin.com/` via Chrome DevTools Protocol (native Node 22
 *      WebSocket, zero npm dependencies):
 *      - fails on any uncaught JS exception (`Runtime.exceptionThrown`) or
 *        SolidJS `[REACTIVITY_HALTED]` console error,
 *      - fails if the `POKOIN · PAGE ERROR` / `Binder Jam` crash screen renders,
 *      - fails if marketplace cards / artwork fail to render (`loadedImgs < 5`).
 *
 * On `CONFIRM` (default 2) consecutive failures it dispatches alarms over:
 *   - Pokoin phone alarm route (`$POKOIN_OPS_ALARM_URL/v1/monitor/alarm`,
 *     same contract and `monitor.token` credential as `pokoin-ops alarm-send`),
 *   - Secretary app push (`$POKOIN_SECRETARY_URL/v1/notify`),
 *   - non-zero exit code so systemd `OnFailure=pokoin-notify@%n.service` mails.
 */

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

export const ALARM_KEY = 'marketplace.down';
export const ALARM_SOURCE = 'pokoin-ops';
export const ALARM_ROUTE = '/v1/monitor/alarm';
export const SECRETARY_ROUTE = '/v1/notify';
export const DEFAULT_SECRETARY_URL = 'https://getsecretary.tech';
export const DEFAULT_CONFIRM = 2;
export const DEFAULT_REMIND_S = 4 * 3600;
export const MIN_MARKETPLACE_LOADED_IMGS = 5;

const CRASH_MARKERS = [
  'POKOIN · PAGE ERROR',
  'Binder Jam',
  'Something went wrong loading this page.',
];

/** Strip control chars, leading '!' (alarm contract), and clamp length. */
export function sanitizeAlarmText(raw, maxLen) {
  let clean = String(raw ?? '')
    .replace(/[\x00-\x1f\x7f]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
  while (clean.startsWith('!')) clean = clean.slice(1).trim();
  if (!clean) clean = 'Pokoin Marketplace check failed';
  const chars = [...clean];
  if (chars.length > maxLen) {
    return `${chars.slice(0, maxLen - 1).join('')}…`;
  }
  return clean;
}

/** Exact 5-field contract of `tools/pokoin-ops/src/alarm.rs::body`. */
export function buildAlarmPayload({ kind, key = ALARM_KEY, title, text }) {
  return {
    kind,
    key,
    title: sanitizeAlarmText(title, 120),
    text: sanitizeAlarmText(text, 1000),
    source: ALARM_SOURCE,
  };
}

/** Exact 5-field contract of `tools/pokoin-ops/src/secretary.rs::notice`. */
export function buildSecretaryPayload({ title, body, dedupKey }) {
  return {
    category: 'system',
    title: sanitizeAlarmText(title, 120),
    body: sanitizeAlarmText(body, 2000),
    dedupKey: sanitizeAlarmText(dedupKey, 200),
    route: '/server-health',
  };
}

/** Evaluate a rendered `/marketplace` DOM + runtime snapshot. */
export function evaluateMarketplaceSnapshot(snap) {
  const failures = [];
  if (!snap || typeof snap !== 'object') {
    return ['marketplace snapshot missing'];
  }
  if (Number(snap.status) >= 400 || Number(snap.status) === 0) {
    failures.push(`marketplace HTTP ${snap.status || 'network-error'}`);
  }
  const exceptions = Array.isArray(snap.exceptions) ? snap.exceptions : [];
  if (exceptions.length > 0) {
    failures.push(`marketplace JS exception: ${exceptions[0]}`);
  }
  const consoleErrors = Array.isArray(snap.consoleErrors) ? snap.consoleErrors : [];
  const halted = consoleErrors.find((msg) => /REACTIVITY_HALTED/i.test(String(msg)));
  if (halted) {
    failures.push(`marketplace reactivity halted: ${halted}`);
  }
  const text = String(snap.bodyText || '');
  for (const marker of CRASH_MARKERS) {
    if (text.includes(marker)) {
      failures.push(`marketplace crash screen detected (${marker})`);
      break;
    }
  }
  const loadedImgs = Number(snap.loadedImgs || 0);
  if (loadedImgs < MIN_MARKETPLACE_LOADED_IMGS) {
    failures.push(`marketplace rendered only ${loadedImgs} loaded images (< ${MIN_MARKETPLACE_LOADED_IMGS})`);
  }
  return failures;
}

/** Evaluate a rendered `/` landing DOM + runtime snapshot. */
export function evaluateLandingSnapshot(snap) {
  const failures = [];
  if (!snap || typeof snap !== 'object') {
    return ['landing snapshot missing'];
  }
  if (Number(snap.status) >= 400 || Number(snap.status) === 0) {
    failures.push(`landing HTTP ${snap.status || 'network-error'}`);
  }
  const exceptions = Array.isArray(snap.exceptions) ? snap.exceptions : [];
  if (exceptions.length > 0) {
    failures.push(`landing JS exception: ${exceptions[0]}`);
  }
  const consoleErrors = Array.isArray(snap.consoleErrors) ? snap.consoleErrors : [];
  const halted = consoleErrors.find((msg) => /REACTIVITY_HALTED/i.test(String(msg)));
  if (halted) {
    failures.push(`landing reactivity halted: ${halted}`);
  }
  const text = String(snap.bodyText || '');
  for (const marker of CRASH_MARKERS) {
    if (text.includes(marker)) {
      failures.push(`landing crash screen detected (${marker})`);
      break;
    }
  }
  if (!/Shop cards/i.test(text) && !/Your cards/i.test(text)) {
    failures.push('landing hero copy missing');
  }
  return failures;
}

/** Pure state transition for debounce, reminder, and recovery notifications. */
export function nextAlarmTransition(prevState, { ok, detail, nowS, confirm = DEFAULT_CONFIRM, remindS = DEFAULT_REMIND_S }) {
  const prev = {
    status: prevState?.status === 'down' ? 'down' : 'up',
    downStreak: Number(prevState?.downStreak || 0),
    since: Number(prevState?.since || 0),
    lastAlertAt: Number(prevState?.lastAlertAt || 0),
    lastDetail: String(prevState?.lastDetail || ''),
  };

  if (ok) {
    const recovered = prev.status === 'down';
    return {
      action: recovered ? 'over' : 'none',
      exitCode: 0,
      state: {
        status: 'up',
        downStreak: 0,
        since: 0,
        lastAlertAt: recovered ? nowS : prev.lastAlertAt,
        lastDetail: '',
      },
    };
  }

  const downStreak = prev.downStreak + 1;
  if (prev.status !== 'down') {
    if (downStreak >= confirm) {
      return {
        action: 'fault',
        exitCode: 1,
        state: {
          status: 'down',
          downStreak,
          since: nowS,
          lastAlertAt: nowS,
          lastDetail: String(detail || ''),
        },
      };
    }
    return {
      action: 'none',
      exitCode: 0,
      state: {
        status: 'up',
        downStreak,
        since: 0,
        lastAlertAt: prev.lastAlertAt,
        lastDetail: String(detail || ''),
      },
    };
  }

  const dueReminder = nowS - prev.lastAlertAt >= remindS;
  return {
    action: dueReminder ? 'reminder' : 'none',
    exitCode: 1,
    state: {
      status: 'down',
      downStreak,
      since: prev.since || nowS,
      lastAlertAt: dueReminder ? nowS : prev.lastAlertAt,
      lastDetail: String(detail || ''),
    },
  };
}

async function fetchJsonWithTimeout(url, timeoutMs = 10000) {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), timeoutMs);
  try {
    const resp = await fetch(url, {
      signal: ctrl.signal,
      headers: { 'User-Agent': 'pokoin-marketplace-alarm/1.0' },
    });
    const text = await resp.text();
    let json = null;
    try {
      json = JSON.parse(text);
    } catch {
      json = null;
    }
    return { ok: resp.ok, status: resp.status, json, text };
  } catch (err) {
    return { ok: false, status: 0, json: null, text: String(err?.message || err) };
  } finally {
    clearTimeout(timer);
  }
}

async function probeApis(baseUrl, apiBaseUrl, cdnBaseUrl) {
  const failures = [];
  const [healthz, home, cdn] = await Promise.all([
    fetchJsonWithTimeout(`${apiBaseUrl}/healthz`, 10000),
    fetchJsonWithTimeout(`${baseUrl}/api/marketplace-home?game=pokemon`, 12000),
    fetchJsonWithTimeout(`${cdnBaseUrl}/health`, 10000),
  ]);

  if (!healthz.ok || !healthz.json?.ok || !healthz.json?.ready) {
    failures.push(`api /healthz bad (HTTP ${healthz.status})`);
  }
  const cards = home.json?.cards;
  if (!home.ok || !Array.isArray(cards) || cards.length < MIN_MARKETPLACE_LOADED_IMGS) {
    failures.push(`marketplace-home bad (HTTP ${home.status}, cards=${Array.isArray(cards) ? cards.length : 'invalid'})`);
  }
  if (!cdn.ok || !cdn.json?.ok) {
    failures.push(`cdn /health bad (HTTP ${cdn.status})`);
  }
  return {
    failures,
    apiSummary: {
      healthzStatus: healthz.status,
      homeStatus: home.status,
      homeCards: Array.isArray(cards) ? cards.length : 0,
      cdnStatus: cdn.status,
    },
  };
}

function findChromeBinary() {
  const candidates = [
    process.env.POKOIN_ALARM_CHROME,
    '/usr/bin/google-chrome',
    '/usr/bin/chromium',
    '/usr/bin/chromium-browser',
  ].filter(Boolean);
  for (const bin of candidates) {
    if (fs.existsSync(bin)) return bin;
  }
  throw new Error('No headless Chrome/Chromium binary found');
}

async function startHeadlessChrome() {
  const chromeBin = findChromeBinary();
  const profileDir = fs.mkdtempSync(path.join(os.tmpdir(), 'pokoin-mkt-alarm-'));
  const proc = spawn(
    chromeBin,
    [
      '--headless=new',
      '--no-sandbox',
      '--disable-gpu',
      '--disable-dev-shm-usage',
      '--disable-extensions',
      '--disable-background-networking',
      '--window-size=1440,900',
      `--user-data-dir=${profileDir}`,
      '--remote-debugging-port=0',
      'about:blank',
    ],
    { stdio: ['ignore', 'ignore', 'pipe'] },
  );

  let stderrBuf = '';
  const wsUrl = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      reject(new Error(`Chrome DevTools startup timeout (${stderrBuf.slice(-300)})`));
    }, 15000);
    proc.stderr.on('data', (chunk) => {
      stderrBuf += chunk.toString('utf8');
      const m = stderrBuf.match(/DevTools listening on (ws:\/\/[^\s]+)/);
      if (m) {
        clearTimeout(timer);
        resolve(m[1]);
      }
    });
    proc.once('exit', (code, sig) => {
      clearTimeout(timer);
      reject(new Error(`Chrome exited early (code=${code}, sig=${sig})`));
    });
  });

  const port = new URL(wsUrl).port;
  const close = async () => {
    try {
      proc.kill('SIGTERM');
    } catch {}
    await new Promise((r) => setTimeout(r, 250));
    try {
      if (!proc.killed) proc.kill('SIGKILL');
    } catch {}
    try {
      fs.rmSync(profileDir, { recursive: true, force: true });
    } catch {}
  };
  return { port, close };
}

class CdpSession {
  constructor(wsUrl) {
    this.wsUrl = wsUrl;
    this.nextId = 1;
    this.pending = new Map();
    this.listeners = new Map();
    this.ws = null;
  }

  async connect() {
    this.ws = new WebSocket(this.wsUrl);
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error('CDP WebSocket connect timeout')), 8000);
      this.ws.addEventListener('open', () => {
        clearTimeout(timer);
        resolve();
      });
      this.ws.addEventListener('error', (err) => {
        clearTimeout(timer);
        reject(new Error(`CDP WebSocket error: ${err?.message || 'unknown'}`));
      });
    });
    this.ws.addEventListener('message', (ev) => {
      let msg;
      try {
        msg = JSON.parse(String(ev.data));
      } catch {
        return;
      }
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject, timer } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        clearTimeout(timer);
        if (msg.error) reject(new Error(msg.error.message || JSON.stringify(msg.error)));
        else resolve(msg.result);
      } else if (msg.method) {
        const list = this.listeners.get(msg.method);
        if (list) {
          for (const fn of list) fn(msg.params || {});
        }
      }
    });
  }

  on(method, fn) {
    if (!this.listeners.has(method)) this.listeners.set(method, []);
    this.listeners.get(method).push(fn);
  }

  send(method, params = {}, timeoutMs = 15000) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`CDP timeout on ${method}`));
      }, timeoutMs);
      this.pending.set(id, { resolve, reject, timer });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }

  close() {
    for (const { reject, timer } of this.pending.values()) {
      clearTimeout(timer);
      reject(new Error('CDP session closed'));
    }
    this.pending.clear();
    try {
      this.ws?.close();
    } catch {}
  }
}

async function probePageWithChrome(port, url, { waitForImgs = 0, settleMs = 12000 } = {}) {
  const targetResp = await fetch(`http://127.0.0.1:${port}/json/new?about:blank`, { method: 'PUT' });
  const target = await targetResp.json();
  const cdp = new CdpSession(target.webSocketDebuggerUrl);
  const exceptions = [];
  const consoleErrors = [];
  let mainStatus = 0;

  try {
    await cdp.connect();
    await cdp.send('Page.enable');
    await cdp.send('Runtime.enable');
    await cdp.send('Network.enable');
    await cdp.send('Emulation.setDeviceMetricsOverride', {
      width: 1440,
      height: 900,
      deviceScaleFactor: 1,
      mobile: false,
    });

    cdp.on('Runtime.exceptionThrown', (params) => {
      const d = params.exceptionDetails || {};
      const desc = d.exception?.description || d.text || 'Uncaught exception';
      exceptions.push(String(desc).split('\n')[0]);
    });
    cdp.on('Runtime.consoleAPICalled', (params) => {
      if (params.type === 'error') {
        const msg = (params.args || []).map((a) => a.value ?? a.description ?? '').join(' ').trim();
        if (msg) consoleErrors.push(msg);
      }
    });
    cdp.on('Network.responseReceived', (params) => {
      if (params.type === 'Document' && mainStatus === 0) {
        mainStatus = Number(params.response?.status || 0);
      }
    });

    const loadEvent = new Promise((resolve) => {
      cdp.on('Page.loadEventFired', () => resolve());
      setTimeout(resolve, 15000);
    });
    await cdp.send('Page.navigate', { url });
    await loadEvent;

    const deadline = Date.now() + settleMs;
    let dom = { bodyText: '', imgCount: 0, loadedImgs: 0 };
    while (Date.now() < deadline) {
      const res = await cdp.send('Runtime.evaluate', {
        expression: `(() => {
          const imgs = [...document.querySelectorAll('img')];
          const loadedImgs = imgs.filter((img) => img.complete && img.naturalWidth > 0).length;
          return {
            bodyText: (document.body?.innerText || '').slice(0, 6000),
            imgCount: imgs.length,
            loadedImgs,
          };
        })()`,
        returnByValue: true,
      });
      dom = res?.result?.value || dom;
      const hasCrash =
        exceptions.length > 0 ||
        consoleErrors.some((e) => /REACTIVITY_HALTED/i.test(e)) ||
        CRASH_MARKERS.some((m) => dom.bodyText.includes(m));
      if (hasCrash) break;
      if (waitForImgs === 0 && (/Shop cards/i.test(dom.bodyText) || /Your cards/i.test(dom.bodyText))) {
        await new Promise((r) => setTimeout(r, 800));
        break;
      }
      if (waitForImgs > 0 && dom.loadedImgs >= waitForImgs) {
        await new Promise((r) => setTimeout(r, 800));
        break;
      }
      await new Promise((r) => setTimeout(r, 400));
    }

    return {
      url,
      status: mainStatus,
      exceptions,
      consoleErrors,
      imgCount: dom.imgCount,
      loadedImgs: dom.loadedImgs,
      bodyText: dom.bodyText,
    };
  } finally {
    cdp.close();
    try {
      await fetch(`http://127.0.0.1:${port}/json/close/${target.id}`);
    } catch {}
  }
}

function readTokenFile(filePath) {
  if (!filePath || !fs.existsSync(filePath)) return '';
  return fs.readFileSync(filePath, 'utf8').trim();
}

function resolveAlarmUrl() {
  const base = (process.env.POKOIN_OPS_ALARM_URL || '').trim().replace(/\/+$/, '');
  if (!base) return '';
  return base.endsWith(ALARM_ROUTE) ? base : `${base}${ALARM_ROUTE}`;
}

async function sendPhoneAlarm({ kind, title, text }) {
  const url = resolveAlarmUrl();
  const credDir = process.env.CREDENTIALS_DIRECTORY || '';
  const token = credDir ? readTokenFile(path.join(credDir, 'monitor.token')) : '';
  if (!url || !token) {
    return { delivered: false, reason: 'missing alarm url or monitor.token' };
  }
  const payload = buildAlarmPayload({ kind, title, text });
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), 30000);
  try {
    const resp = await fetch(url, {
      method: 'POST',
      signal: ctrl.signal,
      headers: {
        'Content-Type': 'application/json',
        Authorization: `Bearer ${token}`,
      },
      body: JSON.stringify(payload),
    });
    return { delivered: resp.ok, status: resp.status };
  } catch (err) {
    return { delivered: false, reason: String(err?.message || err) };
  } finally {
    clearTimeout(timer);
  }
}

async function sendSecretaryPush({ title, body, dedupKey }) {
  const base = (process.env.POKOIN_SECRETARY_URL || DEFAULT_SECRETARY_URL).trim().replace(/\/+$/, '');
  const tokenFile = process.env.POKOIN_SECRETARY_TOKEN_FILE || path.join(os.homedir(), '.config/pokoin/secretary-service.token');
  const token = readTokenFile(tokenFile);
  if (!token) {
    return { delivered: false, reason: `no secretary token at ${tokenFile}` };
  }
  const payload = buildSecretaryPayload({ title, body, dedupKey });
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), 15000);
  try {
    const resp = await fetch(`${base}${SECRETARY_ROUTE}`, {
      method: 'POST',
      signal: ctrl.signal,
      headers: {
        'Content-Type': 'application/json',
        Authorization: `Bearer ${token}`,
      },
      body: JSON.stringify(payload),
    });
    return { delivered: resp.ok, status: resp.status };
  } catch (err) {
    return { delivered: false, reason: String(err?.message || err) };
  } finally {
    clearTimeout(timer);
  }
}

function readState(stateFile) {
  try {
    return JSON.parse(fs.readFileSync(stateFile, 'utf8'));
  } catch {
    return {};
  }
}

function writeStateAtomic(stateFile, state) {
  fs.mkdirSync(path.dirname(stateFile), { recursive: true, mode: 0o700 });
  const tmp = `${stateFile}.tmp.${process.pid}`;
  fs.writeFileSync(tmp, `${JSON.stringify(state, null, 2)}\n`, { mode: 0o600 });
  fs.renameSync(tmp, stateFile);
}

async function runProbe({ baseUrl, apiBaseUrl, cdnBaseUrl, simulateFailure }) {
  if (simulateFailure) {
    return {
      ok: false,
      failures: ['simulated failure: TypeError: Cannot read properties of undefined (reading \'effect\')'],
      summary: { simulated: true },
    };
  }

  const apiRes = await probeApis(baseUrl, apiBaseUrl, cdnBaseUrl);
  const failures = [...apiRes.failures];
  let marketSnap = null;
  let landingSnap = null;

  const chrome = await startHeadlessChrome();
  try {
    marketSnap = await probePageWithChrome(chrome.port, `${baseUrl}/marketplace`, {
      waitForImgs: MIN_MARKETPLACE_LOADED_IMGS,
      settleMs: 14000,
    });
    failures.push(...evaluateMarketplaceSnapshot(marketSnap));

    landingSnap = await probePageWithChrome(chrome.port, `${baseUrl}/`, {
      waitForImgs: 0,
      settleMs: 10000,
    });
    failures.push(...evaluateLandingSnapshot(landingSnap));
  } finally {
    await chrome.close();
  }

  return {
    ok: failures.length === 0,
    failures,
    summary: {
      api: apiRes.apiSummary,
      marketplace: marketSnap
        ? {
            status: marketSnap.status,
            loadedImgs: marketSnap.loadedImgs,
            imgCount: marketSnap.imgCount,
            exceptions: marketSnap.exceptions.length,
          }
        : null,
      landing: landingSnap
        ? {
            status: landingSnap.status,
            loadedImgs: landingSnap.loadedImgs,
            exceptions: landingSnap.exceptions.length,
          }
        : null,
    },
  };
}

async function main() {
  const args = new Set(process.argv.slice(2));
  const dryRun = args.has('--dry-run');
  const once = args.has('--once');
  const simulateFailure = args.has('--simulate-failure');
  const testAlarm = args.has('--test-alarm');

  const baseUrl = (process.env.POKOIN_MARKETPLACE_URL || 'https://pokoin.com').replace(/\/+$/, '');
  const apiBaseUrl = (process.env.POKOIN_API_URL || 'https://api.pokoin.com').replace(/\/+$/, '');
  const cdnBaseUrl = (process.env.POKOIN_CDN_URL || 'https://cdn.pokoin.com').replace(/\/+$/, '');
  const confirm = Math.max(1, Number(process.env.POKOIN_MARKETPLACE_CONFIRM || DEFAULT_CONFIRM));
  const remindS = Math.max(60, Number(process.env.POKOIN_MARKETPLACE_REMIND_S || DEFAULT_REMIND_S));
  const stateDir = process.env.POKOIN_MARKETPLACE_STATE_DIR || path.join(os.homedir(), '.local/state/pokoin-marketplace-alarm');
  const stateFile = path.join(stateDir, 'state.json');

  if (testAlarm) {
    const [phone, secretary] = await Promise.all([
      sendPhoneAlarm({
        kind: 'test',
        title: 'Pokoin Marketplace alarm test',
        text: 'Marketplace browser + API alarm route verified.',
      }),
      sendSecretaryPush({
        title: 'Pokoin Marketplace alarm test',
        body: 'Marketplace live browser + API monitor is armed and verified.',
        dedupKey: `pokoin:marketplace:test:${Math.floor(Date.now() / 1000)}`,
      }),
    ]);
    console.log(JSON.stringify({ event: 'alarm_test', phone, secretary }));
    process.exit(phone.delivered || secretary.delivered ? 0 : 1);
  }

  const probe = await runProbe({ baseUrl, apiBaseUrl, cdnBaseUrl, simulateFailure });
  const nowS = Math.floor(Date.now() / 1000);
  const detail = probe.failures.join('; ');

  if (once && dryRun) {
    console.log(JSON.stringify({ event: 'probe', ok: probe.ok, failures: probe.failures, summary: probe.summary }, null, 2));
    process.exit(probe.ok ? 0 : 1);
  }

  const prevState = readState(stateFile);
  const transition = nextAlarmTransition(prevState, {
    ok: probe.ok,
    detail,
    nowS,
    confirm,
    remindS,
  });

  if (!dryRun) {
    writeStateAtomic(stateFile, transition.state);
  }

  let phoneResult = null;
  let secretaryResult = null;
  if (transition.action !== 'none') {
    const title =
      transition.action === 'over'
        ? 'Pokoin Marketplace recovered'
        : transition.action === 'reminder'
          ? 'Pokoin Marketplace is still down'
          : 'Pokoin Marketplace is down';
    const text =
      transition.action === 'over'
        ? 'Pokoin Marketplace and landing page are healthy again in headless Chrome and API probes.'
        : `Pokoin Marketplace failed ${transition.state.downStreak} checks in a row: ${detail}`;

    if (dryRun) {
      phoneResult = { dryRun: true, payload: buildAlarmPayload({ kind: transition.action, title, text }) };
      secretaryResult = {
        dryRun: true,
        payload: buildSecretaryPayload({
          title,
          body: text,
          dedupKey: `pokoin:marketplace:${transition.action}`,
        }),
      };
    } else {
      [phoneResult, secretaryResult] = await Promise.all([
        sendPhoneAlarm({ kind: transition.action, title, text }),
        sendSecretaryPush({
          title,
          body: text,
          dedupKey: `pokoin:marketplace:${transition.action}`,
        }),
      ]);
    }
  }

  const record = {
    at: new Date().toISOString(),
    ok: probe.ok,
    status: transition.state.status,
    downStreak: transition.state.downStreak,
    action: transition.action,
    failures: probe.failures,
    summary: probe.summary,
    phone: phoneResult,
    secretary: secretaryResult,
  };
  console.log(JSON.stringify(record));
  process.exit(transition.exitCode);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((err) => {
    console.error(JSON.stringify({ at: new Date().toISOString(), ok: false, error: String(err?.message || err) }));
    process.exit(1);
  });
}
