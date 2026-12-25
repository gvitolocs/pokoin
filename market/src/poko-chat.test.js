import test from 'node:test';
import assert from 'node:assert/strict';
import {
  isCardTraderSyncPrompt,
  isPriceDropAlertPrompt,
  normalizePokoEvent,
  pokoAccess,
  pokoEventsSignature,
} from './poko-chat.js';

test('pokoAccess is signed-out before a session', () => {
  assert.equal(pokoAccess(), 'signed-out');
  assert.equal(pokoAccess({ signedIn: false, profileKnown: true, silver: true }), 'signed-out');
});

test('pokoAccess waits for the profile before it locks', () => {
  assert.equal(pokoAccess({ signedIn: true, profileKnown: false, silver: false }), 'unknown');
});

test('pokoAccess locks the assistant for a member without Silver', () => {
  assert.equal(pokoAccess({ signedIn: true, profileKnown: true, silver: false }), 'locked');
});

test('pokoAccess opens the assistant for a member with Silver', () => {
  assert.equal(pokoAccess({ signedIn: true, profileKnown: true, silver: true }), 'open');
});

test('normalizePokoEvent keeps the sync prompt metadata', () => {
  const metadata = {
    kind: 'cardtrader_sync_prompt',
    batchId: 'batch-1',
    truncated: false,
    productIds: ['ct-1', 'ct-2'],
    items: [{ ctProductId: 'ct-1', cardName: 'Pikachu', mismatchKind: 'ct_only' }],
  };
  const event = normalizePokoEvent({
    id: 'evt-1',
    role: 'assistant',
    text: 'Three CardTrader listings are not on Pokoin.',
    source: 'cardtrader_sync_prompt',
    metadata,
    createdAt: '2026-12-20T00:00:00Z',
  });
  assert.equal(event.source, 'cardtrader_sync_prompt');
  assert.deepEqual(event.metadata, metadata);
});

test('normalizePokoEvent drops metadata that is not an object', () => {
  assert.equal(normalizePokoEvent({ id: 'a', metadata: null }).metadata, null);
  assert.equal(normalizePokoEvent({ id: 'b', metadata: 'cardtrader_sync_prompt' }).metadata, null);
  assert.equal(normalizePokoEvent({ id: 'c' }).metadata, null);
});

test('pokoEventsSignature separates prompts by metadata kind and batch', () => {
  const base = { id: 'evt-1', role: 'assistant', text: 'sync review', source: 'cardtrader_sync_prompt' };
  const first = pokoEventsSignature([normalizePokoEvent({ ...base, metadata: { kind: 'cardtrader_sync_prompt', batchId: 'batch-1' } })]);
  const second = pokoEventsSignature([normalizePokoEvent({ ...base, metadata: { kind: 'cardtrader_sync_prompt', batchId: 'batch-2' } })]);
  const plain = pokoEventsSignature([normalizePokoEvent(base)]);
  assert.notEqual(first, second);
  assert.notEqual(first, plain);
  // The same prompt twice still fingerprints the same, so idle polls skip setState.
  assert.equal(
    first,
    pokoEventsSignature([normalizePokoEvent({ ...base, metadata: { kind: 'cardtrader_sync_prompt', batchId: 'batch-1' } })]),
  );
});

test('isCardTraderSyncPrompt matches the source or the metadata kind', () => {
  assert.equal(isCardTraderSyncPrompt({ source: 'cardtrader_sync_prompt' }), true);
  assert.equal(isCardTraderSyncPrompt({ metadata: { kind: 'cardtrader_sync_prompt' } }), true);
  assert.equal(isCardTraderSyncPrompt({ source: 'hermes', metadata: { kind: 'other' } }), false);
  assert.equal(isCardTraderSyncPrompt(null), false);
  assert.equal(isCardTraderSyncPrompt(undefined), false);
});
test('isPriceDropAlertPrompt matches the source or the metadata kind', () => {
  assert.equal(isPriceDropAlertPrompt({ source: 'price_drop_alert' }), true);
  assert.equal(isPriceDropAlertPrompt({ metadata: { kind: 'price_drop_alert' } }), true);
  assert.equal(isPriceDropAlertPrompt({ source: 'cardtrader_sync_prompt' }), false);
  assert.equal(isPriceDropAlertPrompt(null), false);
  assert.equal(isPriceDropAlertPrompt(undefined), false);
});
