import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import {
  API_RETRY_DELAYS_MS,
  isGatewayStatus,
  retriesRequest,
  withGatewayRetry,
} from './api-retry.js';

function gatewayFailure(message = '502 from the tunnel') {
  const error = new Error(message);
  error.gatewayFailure = true;
  return error;
}

function recorder() {
  const waits = [];
  return { waits, wait: async (ms) => { waits.push(ms); } };
}

function failingWriter() {
  let attempts = 0;
  return {
    get attempts() { return attempts; },
    attempt: () => { attempts += 1; throw gatewayFailure(); },
  };
}

describe('api-retry', () => {
  it('recognises the gateway statuses the load balancer and tunnel answer', () => {
    assert.equal(isGatewayStatus(502), true);
    assert.equal(isGatewayStatus('524'), true);
    assert.equal(isGatewayStatus(530), true);
    assert.equal(isGatewayStatus(500), false);
    assert.equal(isGatewayStatus(404), false);
  });

  it('retries reads and OPTIONS, never a write, unless the caller opts in', () => {
    assert.equal(retriesRequest(), true);
    for (const method of ['GET', 'get', 'HEAD', 'OPTIONS']) {
      assert.equal(retriesRequest({ method }), true, method);
    }
    for (const method of ['POST', 'PUT', 'PATCH', 'DELETE']) {
      assert.equal(retriesRequest({ method }), false, method);
      assert.equal(retriesRequest({ method, retry: true }), true, method);
    }
    assert.equal(retriesRequest({ method: 'GET', retry: false }), false);
  });

  it('retries a read through every delay before giving up', async () => {
    const { waits, wait } = recorder();
    const writer = failingWriter();
    await assert.rejects(withGatewayRetry(writer.attempt, { wait }), /502/);
    assert.equal(writer.attempts, API_RETRY_DELAYS_MS.length + 1);
    assert.deepEqual(waits, API_RETRY_DELAYS_MS);
  });

  it('does not repeat a write, and does when the caller says it is harmless', async () => {
    const { waits, wait } = recorder();
    const writer = failingWriter();
    await assert.rejects(
      withGatewayRetry(writer.attempt, { method: 'POST', wait }),
      /502/
    );
    assert.equal(writer.attempts, 1);
    assert.deepEqual(waits, []);

    const optedIn = failingWriter();
    await assert.rejects(
      withGatewayRetry(optedIn.attempt, { method: 'POST', retry: true, wait }),
      /502/
    );
    assert.equal(optedIn.attempts, API_RETRY_DELAYS_MS.length + 1);
    assert.deepEqual(waits, API_RETRY_DELAYS_MS);
  });

  it('returns the first success and waits only for the failures before it', async () => {
    const { waits, wait } = recorder();
    let attempts = 0;
    const value = await withGatewayRetry(() => {
      attempts += 1;
      if (attempts < 3) throw gatewayFailure();
      return 'ok';
    }, { wait });
    assert.equal(value, 'ok');
    assert.equal(attempts, 3);
    assert.deepEqual(waits, API_RETRY_DELAYS_MS);
  });

  it('throws an error the gateway did not produce straight through', async () => {
    const { waits, wait } = recorder();
    let attempts = 0;
    await assert.rejects(
      withGatewayRetry(() => {
        attempts += 1;
        throw new Error('404 body');
      }, { wait }),
      /404 body/
    );
    assert.equal(attempts, 1);
    assert.deepEqual(waits, []);
  });
});