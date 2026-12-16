import assert from 'node:assert/strict';
import test from 'node:test';

import {
  clearScanPokoContext,
  isScanDeskPath,
  peekScanPokoContext,
  setScanPokoContext,
} from './scan-poko-context.js';
import { buildPokoPageContext } from './poko-chat.js';

test('isScanDeskPath recognizes Scan Desk routes with and without game slugs', () => {
  assert.equal(isScanDeskPath('/inventory/scan'), true);
  assert.equal(isScanDeskPath('/dashboard/scan'), true);
  assert.equal(isScanDeskPath('/scan'), true);
  assert.equal(isScanDeskPath('/riftbound/inventory/scan?foo=1'), true);
  assert.equal(isScanDeskPath('/one-piece/dashboard/scan/'), true);
  assert.equal(isScanDeskPath('/marketplace/en/cards/12345'), false);
  assert.equal(isScanDeskPath('/mypokoin'), false);
  assert.equal(isScanDeskPath(''), false);
});

test('buildPokoPageContext attaches scan context only on Scan Desk routes', () => {
  clearScanPokoContext();
  setScanPokoContext({
    batchId: 'd729f34c-8e71-4206-bf4e-889d54ddcfbe',
    intent: 'list',
    view: 'grid',
    sort: 'price:asc',
    currency: 'eur',
    focusedItemId: 'item-1',
    selectedItemIds: ['item-1', 'item-2', 'item-1'],
    pricingReasons: { 'item-1': 'CardTrader has no price for this card', '': 'ignored' },
  });

  const onScan = buildPokoPageContext({ pathname: '/inventory/scan' });
  assert.deepEqual(onScan.scan, {
    batchId: 'd729f34c-8e71-4206-bf4e-889d54ddcfbe',
    intent: 'list',
    view: 'grid',
    sort: 'price:asc',
    currency: 'EUR',
    focusedItemId: 'item-1',
    selectedItemIds: ['item-1', 'item-2'],
    pricingReasons: { 'item-1': 'CardTrader has no price for this card' },
  });

  const offScan = buildPokoPageContext({ pathname: '/marketplace/en/cards/222410' });
  assert.equal(offScan.scan, undefined);

  clearScanPokoContext();
  assert.equal(peekScanPokoContext(), null);
  assert.equal(buildPokoPageContext({ pathname: '/inventory/scan' }).scan, undefined);
});
