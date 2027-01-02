import assert from 'node:assert/strict';
import { test } from 'node:test';
import { headerLines, redirectLines } from '../scripts/write-cloudflare-web-routing.mjs';
import { isExtensionFramePath, withAuthRobots } from './pokoin-origin.js';

/** The lines under one path of the `_headers` file that pokoin.com is served with. */
const block = (path) => headerLines().split('\n\n').map((part) => part.trim().split('\n').map((line) => line.trim()))
  .find(([first]) => first === path)?.slice(1) || [];

const page = (headers = {}) => new Response('<html></html>', { headers: { 'content-type': 'text/html', ...headers } });

const TOOL_PATHS = ['/app/signin', '/app/signin/', '/app/connect', '/app/connect/', '/app/basket', '/app/basket/'];

test('pokoin.com never shows the page where a phone or a tool is answered inside another page', () => {
  for (const path of TOOL_PATHS) {
    const lines = block(path);
    assert.ok(lines.includes('X-Frame-Options: DENY'), path);
    assert.ok(lines.includes('Referrer-Policy: no-referrer'), path);
    assert.ok(lines.includes('X-Robots-Tag: noindex, nofollow'), path);
    const policy = lines.filter((line) => line.startsWith('Content-Security-Policy:'));
    assert.equal(policy.length, 1);
    assert.match(policy[0], /frame-ancestors 'none'/);
    assert.match(policy[0], /base-uri 'self'/);
    assert.match(policy[0], /script-src 'self'/);
    // The values of `/*` are taken away first, or the two would be joined into one header.
    for (const name of ['Content-Security-Policy', 'Referrer-Policy']) {
      assert.ok(lines.indexOf(`! ${name}`) >= 0 && lines.indexOf(`! ${name}`) < lines.findIndex((line) => line.startsWith(`${name}:`)), name);
    }
    assert.ok(redirectLines().includes(`${path} /market/app 200`), path);
  }
});

test('the rest of the site keeps one policy of its own', () => {
  const policy = block('/*').filter((line) => line.startsWith('Content-Security-Policy:'));
  assert.equal(policy.length, 1);
  assert.match(policy[0], /frame-ancestors 'self' chrome-extension:;/);
});

test('the origin worker follows the same rule', () => {
  for (const path of TOOL_PATHS) {
    const { headers } = withAuthRobots(page({
      'content-security-policy': "base-uri 'self'; frame-ancestors 'self' chrome-extension:; script-src 'self'",
      'referrer-policy': 'strict-origin-when-cross-origin',
    }), path);
    assert.equal(headers.get('x-frame-options'), 'DENY');
    assert.equal(headers.get('referrer-policy'), 'no-referrer');
    assert.equal(headers.get('x-robots-tag'), 'noindex, nofollow');
    const policy = headers.get('content-security-policy');
    assert.equal(policy.match(/frame-ancestors/g).length, 1);
    assert.match(policy, /frame-ancestors 'none'$/);
    assert.match(policy, /script-src 'self'/);
  }
  for (const path of TOOL_PATHS) {
    assert.equal(withAuthRobots(page(), path).headers.get('content-security-policy'), "frame-ancestors 'none'", path);
    assert.equal(isExtensionFramePath(path), false, path);
  }
});

test('/auth keeps its own rules, and other pages are left alone', () => {
  const auth = withAuthRobots(page(), '/auth').headers;
  assert.equal(auth.get('x-robots-tag'), 'noindex, nofollow');
  assert.equal(auth.get('x-frame-options'), null);
  for (const path of ['/', '/app/return/buy', '/app/signin/x', '/app/connect/x', '/app/basket/x', '/marketplace']) {
    assert.equal(withAuthRobots(page(), path).headers.get('x-robots-tag'), null, path);
  }
});
