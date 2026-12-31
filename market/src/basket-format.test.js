import test from 'node:test';
import assert from 'node:assert/strict';
import { basketLowStockText, basketMessageText, basketSellerOf } from './basket-format.js';
import { VAULT_SELLER_UID } from './vault.js';

test('basketSellerOf names a vault row Pokoin', () => {
  assert.equal(basketSellerOf({
    sellerUid: VAULT_SELLER_UID,
    sellerName: 'Card Shop',
  }), 'Pokoin');
});

test('basketSellerOf names a vault parcel Pokoin', () => {
  assert.equal(basketSellerOf({
    sellerUid: VAULT_SELLER_UID,
    sellerUsername: 'card-shop',
    sellerName: 'Card Shop',
  }), 'Pokoin');
});

test('basketSellerOf keeps a normal seller name', () => {
  assert.equal(basketSellerOf({ sellerUid: 'seller-a', sellerName: 'Card Shop' }), 'Card Shop');
});

test('basketLowStockText says depot for a vault row and this seller otherwise', () => {
  assert.equal(basketLowStockText({ sellerUid: VAULT_SELLER_UID }, 1), 'Only 1 left in depot.');
  assert.equal(basketLowStockText({ sellerUid: 'seller-a' }, 1), 'Only 1 left from this seller.');
});

test('basketMessageText names the vault Pokoin', () => {
  const text = basketMessageText({
    kind: 'gone',
    name: 'Ivysaur',
    sellerUid: VAULT_SELLER_UID,
    sellerName: 'Card Shop',
  }, String);
  assert.equal(text, 'Ivysaur from Pokoin is no longer available. It is unticked and stays below until you delete it.');
});
