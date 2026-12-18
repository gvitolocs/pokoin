import test from 'node:test';
import assert from 'node:assert/strict';
import { isPowerToolsPath, isSellerDeskPath } from './seller-desk-skeleton-helpers.js';

test('isSellerDeskPath matches StockNav routes and excludes ScanDesk & public pages', () => {
  assert.equal(isSellerDeskPath('/mypokoin'), true);
  assert.equal(isSellerDeskPath('/mypokoin/tax'), true);
  assert.equal(isSellerDeskPath('/onepiece/mypokoin/tax'), true);
  assert.equal(isSellerDeskPath('/mypokoin/fulfilment'), true);
  assert.equal(isSellerDeskPath('/mypokoin/jobs'), true);
  assert.equal(isSellerDeskPath('/sales'), true);
  assert.equal(isSellerDeskPath('/orders'), true);
  assert.equal(isSellerDeskPath('/bought'), true);
  assert.equal(isSellerDeskPath('/stock'), true);
  assert.equal(isSellerDeskPath('/inventory/sync-review'), true);

  // ScanDesk has its own dedicated ScanDeskSkeleton.
  assert.equal(isSellerDeskPath('/inventory/scan'), false);
  assert.equal(isSellerDeskPath('/dashboard/scan'), false);

  // Public / non-rail pages.
  assert.equal(isSellerDeskPath('/'), false);
  assert.equal(isSellerDeskPath('/marketplace'), false);
  assert.equal(isSellerDeskPath('/profile'), false);
});

test('isPowerToolsPath identifies the 7 Power Tools workspaces including game prefixes', () => {
  for (const p of [
    '/mypokoin/tax',
    '/magic/mypokoin/tax',
    '/mypokoin/fulfilment',
    '/mypokoin/bulk-edit',
    '/mypokoin/relist',
    '/mypokoin/expansion-bulk',
    '/mypokoin/rarity-floors',
    '/mypokoin/jobs',
  ]) {
    assert.equal(isPowerToolsPath(p), true, p);
  }
  assert.equal(isPowerToolsPath('/mypokoin'), false);
  assert.equal(isPowerToolsPath('/sales'), false);
});
