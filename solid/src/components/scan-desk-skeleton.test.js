import test from 'node:test';
import assert from 'node:assert/strict';
import {
  isScanDeskPath,
  readSavedRailCollapsed,
  readSavedScanView,
  readSavedScanZoom,
} from './scan-desk-skeleton-helpers.js';

function mem(data = {}) {
  return { getItem: (k) => (k in data ? data[k] : null) };
}

test('isScanDeskPath matches direct and game-prefixed scan routes only', () => {
  assert.equal(isScanDeskPath('/inventory/scan'), true);
  assert.equal(isScanDeskPath('/dashboard/scan'), true);
  assert.equal(isScanDeskPath('/one-piece/inventory/scan'), true);
  assert.equal(isScanDeskPath('/inventory/scan/'), true);
  assert.equal(isScanDeskPath('/mypokoin'), false);
  assert.equal(isScanDeskPath('/inventory/scanner-help'), false);
  assert.equal(isScanDeskPath(''), false);
});

test('readSavedScanView defaults to table and preserves grid', () => {
  assert.equal(readSavedScanView(mem({})), 'table');
  assert.equal(readSavedScanView(mem({ 'scan:view': 'grid' })), 'grid');
  assert.equal(readSavedScanView(mem({ 'scan:view': 'junk' })), 'table');
  assert.equal(readSavedScanView(null), 'table');
});

test('readSavedScanZoom clamps valid zoom and defaults to 5', () => {
  assert.equal(readSavedScanZoom(mem({})), 5);
  assert.equal(readSavedScanZoom(mem({ 'pokoin.gridZoom': '2' })), 2);
  assert.equal(readSavedScanZoom(mem({ 'pokoin.gridZoom': '99' })), 5);
  assert.equal(readSavedScanZoom(mem({ 'pokoin.gridZoom': 'abc' })), 5);
});

test('readSavedRailCollapsed mirrors StockNav default false', () => {
  assert.equal(readSavedRailCollapsed(mem({})), false);
  assert.equal(readSavedRailCollapsed(mem({ 'pokoin.sellerRailCollapsed': '1' })), true);
  assert.equal(readSavedRailCollapsed(mem({ 'pokoin.sellerRailCollapsed': 'true' })), true);
  assert.equal(readSavedRailCollapsed(mem({ 'pokoin.sellerRailCollapsed': '0' })), false);
});
