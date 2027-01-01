import assert from 'node:assert/strict';
import { test } from 'node:test';
import { isExtensionFramePath, withAuthRobots } from './pokoin-origin.js';

const page = (headers = {}) => new Response('<html></html>', { headers: { 'content-type': 'text/html', ...headers } });

test('the page where a phone says yes cannot be framed, names itself to nobody and stays out of search', () => {
  for (const path of ['/app/signin', '/app/signin/']) {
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
    assert.match(policy, /base-uri 'self'/);
    assert.match(policy, /script-src 'self'/);
  }
  assert.equal(withAuthRobots(page(), '/app/signin').headers.get('content-security-policy'), "frame-ancestors 'none'");
  assert.equal(isExtensionFramePath('/app/signin'), false);
});

test('/auth keeps its own rules, and other pages are left alone', () => {
  const auth = withAuthRobots(page(), '/auth').headers;
  assert.equal(auth.get('x-robots-tag'), 'noindex, nofollow');
  assert.equal(auth.get('x-frame-options'), null);
  for (const path of ['/', '/app/return/buy', '/app/signin/x', '/marketplace']) {
    assert.equal(withAuthRobots(page(), path).headers.get('x-robots-tag'), null, path);
  }
});
