import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { wantsWorkingHtml, workingPageHtml } from '../../workers/working-page.js';

/** An inline `<script>` needs a CSP hash or nonce; the edge policy carries neither. */
const INLINE_SCRIPT = /<script(?![^>]*\bsrc=)[^>]*>/i;
const SRC = '<script src="/home/working.js" defer></script>';
/** The ids home/working.js drives. A page without one of them is a dead button. */
const HANDLES = ['wm-status', 'wm-retry', 'wm-badge', 'wm-sub', 'wm-fill'];

const read = (relative) => readFileSync(new URL(relative, import.meta.url), 'utf8');
const idsFor = (html) => HANDLES.filter((id) => !html.includes(`id="${id}"`));

test('/working ships no inline script (P0-WEB-1)', () => {
  const html = read('../../home/working.html');
  assert.equal(INLINE_SCRIPT.test(html), false, 'home/working.html carries an inline <script>');
  assert.ok(html.includes(SRC), 'home/working.html does not load /home/working.js');
});

test('the Worker fallback page ships no inline script (P0-WEB-1)', () => {
  for (const mode of ['maintenance', 'offline']) {
    const html = workingPageHtml({ mode });
    assert.equal(INLINE_SCRIPT.test(html), false, `workingPageHtml({ mode: '${mode}' }) carries an inline <script>`);
    assert.ok(html.includes(SRC), `workingPageHtml({ mode: '${mode}' }) does not load /home/working.js`);
  }
});

test('every page that loads the poller gives it its elements', () => {
  assert.deepEqual(idsFor(read('../../home/working.html')), []);
  assert.deepEqual(idsFor(workingPageHtml({ mode: 'maintenance' })), []);
});

test('the poller checks health and answers the network events', () => {
  const js = read('../../home/working.js');
  assert.match(js, /getElementById\('wm-retry'\)/);
  assert.match(js, /fetch\('\/api\/healthz'/);
  assert.match(js, /addEventListener\('online'/);
  assert.match(js, /addEventListener\('offline'/);
});

test('the poller is served as an asset, never as the fallback document', () => {
  const request = (url) => ({ url, headers: { get: () => '' } });
  // The script itself must not come back as maintenance HTML, or the page could not
  // load its own retry loop during an outage.
  assert.equal(wantsWorkingHtml(request('https://pokoin.com/home/working.js')), false);
  assert.equal(wantsWorkingHtml(request('https://pokoin.com/working')), true);
});
