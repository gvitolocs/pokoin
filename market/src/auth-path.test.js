import assert from 'node:assert/strict';
import { test } from 'node:test';
import { AFTER_SIGN_IN, isSignInStagePath, safeAuthPath } from './auth-path.js';

test('a path on this site is kept whole', () => {
  for (const path of ['/cart', '/one-piece/marketplace?q=nami#top', '/', '/connect/cardrails?state=a&b=c', '/authors']) {
    assert.equal(safeAuthPath(path), path);
  }
});

test('anything else goes to the marketplace', () => {
  for (const path of [
    null, undefined, '', 'cart', 'https://example.com', '//example.com', '/\\example.com', '/\t/example.com',
    '/\n/example.com', '/cart\\..\\x', 'javascript:alert(1)', ' /cart',
  ]) assert.equal(safeAuthPath(path), AFTER_SIGN_IN, JSON.stringify(path));
});

test('the sign-in pages never lead back to themselves', () => {
  for (const path of ['/auth', '/auth?from=/cart', '/auth/', '/app/signin', '/app/signin#x']) {
    assert.equal(safeAuthPath(path), AFTER_SIGN_IN);
  }
  assert.equal(safeAuthPath('/auth', '/profile'), '/profile');
});

test('only the two sign-in pages fill the window', () => {
  assert.ok(isSignInStagePath('/auth') && isSignInStagePath('/auth/') && isSignInStagePath('/app/signin'));
  assert.ok(!isSignInStagePath('/app/return/buy') && !isSignInStagePath('/authors') && !isSignInStagePath('/'));
});
