#!/usr/bin/env node
/**
 * Stateless Pokoin Marketplace live browser + API probe invoked by `pokoin-ops sentinel`.
 *
 * Prints one JSON object to stdout (`{ ok, failures, summary }`) and exits 0 whenever
 * the probe itself completed (even when `ok` is false). Holds no credentials, writes no
 * state, and sends no alerts — `pokoin-ops` owns debouncing, Secretary health/push,
 * alert mail, and the phone alarm queue (`alarms.json` -> `pokoin-alarm-send.service`).
 */

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

export const MIN_MARKETPLACE_LOADED_IMGS = 5;

const CRASH_MARKERS = [
  'POKOIN · PAGE ERROR',
  'Binder Jam',
  'Something went wrong loading this page.',
];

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

async function fetchJsonWithTimeout(url, timeoutMs = 8000) {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), timeoutMs);
  try {
    const resp = await fetch(url, {
      signal: ctrl.signal,
      headers: { 'User-Agent': 'pokoin-marketplace-probe/1.0' },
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
    fetchJsonWithTimeout(`${apiBaseUrl}/healthz`, 8000),
    fetchJsonWithTimeout(`${baseUrl}/api/marketplace-home?game=pokemon`, 10000),
    fetchJsonWithTimeout(`${cdnBaseUrl}/health`, 8000),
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
    process.env.POKOIN_PROBE_CHROME,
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
  const profileDir = fs.mkdtempSync(path.join(os.tmpdir(), 'pokoin-mkt-probe-'));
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

  let cleaned = false;
  const cleanupSync = () => {
    if (cleaned) return;
    cleaned = true;
    try { proc.kill('SIGKILL'); } catch {}
    try { fs.rmSync(profileDir, { recursive: true, force: true }); } catch {}
  };
  process.once('exit', cleanupSync);
  process.once('SIGTERM', () => { cleanupSync(); process.exit(143); });
  process.once('SIGINT', () => { cleanupSync(); process.exit(130); });

  let stderrBuf = '';
  const wsUrl = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      reject(new Error(`Chrome DevTools startup timeout (${stderrBuf.slice(-300)})`));
    }, 12000);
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
    try { proc.kill('SIGTERM'); } catch {}
    await new Promise((r) => setTimeout(r, 200));
    cleanupSync();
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
      const timer = setTimeout(() => reject(new Error('CDP WebSocket connect timeout')), 6000);
      this.ws.addEventListener('open', () => { clearTimeout(timer); resolve(); });
      this.ws.addEventListener('error', (err) => {
        clearTimeout(timer);
        reject(new Error(`CDP WebSocket error: ${err?.message || 'unknown'}`));
      });
    });
    this.ws.addEventListener('message', (ev) => {
      let msg;
      try { msg = JSON.parse(String(ev.data)); } catch { return; }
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

  send(method, params = {}, timeoutMs = 10000) {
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
    try { this.ws?.close(); } catch {}
  }
}

async function probePageWithChrome(port, url, { waitForImgs = 0, settleMs = 10000 } = {}) {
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
      setTimeout(resolve, 12000);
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
        await new Promise((r) => setTimeout(r, 600));
        break;
      }
      if (waitForImgs > 0 && dom.loadedImgs >= waitForImgs) {
        await new Promise((r) => setTimeout(r, 600));
        break;
      }
      await new Promise((r) => setTimeout(r, 350));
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
    try { await fetch(`http://127.0.0.1:${port}/json/close/${target.id}`); } catch {}
  }
}

async function main() {
  const baseUrl = (process.env.POKOIN_MARKETPLACE_URL || 'https://pokoin.com').replace(/\/+$/, '');
  const apiBaseUrl = (process.env.POKOIN_API_URL || 'https://api.pokoin.com').replace(/\/+$/, '');
  const cdnBaseUrl = (process.env.POKOIN_CDN_URL || 'https://cdn.pokoin.com').replace(/\/+$/, '');

  const apiRes = await probeApis(baseUrl, apiBaseUrl, cdnBaseUrl);
  const failures = [...apiRes.failures];
  let marketSnap = null;
  let landingSnap = null;

  const chrome = await startHeadlessChrome();
  try {
    marketSnap = await probePageWithChrome(chrome.port, `${baseUrl}/marketplace`, {
      waitForImgs: MIN_MARKETPLACE_LOADED_IMGS,
      settleMs: 12000,
    });
    failures.push(...evaluateMarketplaceSnapshot(marketSnap));

    landingSnap = await probePageWithChrome(chrome.port, `${baseUrl}/`, {
      waitForImgs: 0,
      settleMs: 8000,
    });
    failures.push(...evaluateLandingSnapshot(landingSnap));
  } finally {
    await chrome.close();
  }

  console.log(JSON.stringify({
    ok: failures.length === 0,
    failures,
    summary: {
      api: apiRes.apiSummary,
      marketplace: marketSnap
        ? { status: marketSnap.status, loadedImgs: marketSnap.loadedImgs, imgCount: marketSnap.imgCount, exceptions: marketSnap.exceptions.length }
        : null,
      landing: landingSnap
        ? { status: landingSnap.status, loadedImgs: landingSnap.loadedImgs, exceptions: landingSnap.exceptions.length }
        : null,
    },
  }));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((err) => {
    console.error(String(err?.message || err));
    process.exit(1);
  });
}
