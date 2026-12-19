// HTTP client for `/api/marketplace-safe` (Trade Safe binder & live trade completion).

import { scanApiOrigin } from './scan-api.js';

async function safeRequest(path, { method = 'GET', body, token } = {}) {
  const res = await fetch(`${scanApiOrigin()}${path}`, {
    method,
    headers: {
      Accept: 'application/json',
      ...(token ? { Authorization: `Bearer ${token}` } : {}),
      ...(body ? { 'Content-Type': 'application/json' } : {}),
    },
    body: body ? JSON.stringify(body) : undefined,
    cache: 'no-store',
  });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) {
    const err = new Error(data.error || `Safe request failed (${res.status})`);
    err.status = res.status;
    err.code = data.code || '';
    throw err;
  }
  return data;
}

export const fetchSafeItems = (token) => safeRequest('/api/marketplace-safe', { token });

export const addSafeItem = (item, token) => safeRequest('/api/marketplace-safe?action=add', {
  method: 'POST',
  body: item,
  token,
});

export const updateSafeItem = (patch, token) => safeRequest('/api/marketplace-safe?action=update', {
  method: 'POST',
  body: patch,
  token,
});

export const removeSafeItem = ({ itemId, quantity = 1, all = false }, token) => safeRequest('/api/marketplace-safe?action=remove', {
  method: 'POST',
  body: { itemId, quantity, all },
  token,
});

export const completeSafeTrade = ({ given = [], received = [] }, token) => safeRequest('/api/marketplace-safe?action=complete_trade', {
  method: 'POST',
  body: { given, received },
  token,
});
