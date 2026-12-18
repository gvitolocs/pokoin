/**
 * Pure tokenized lookup for filtering the ScanDesk queue by name, set,
 * collector number, language, condition, finish, location/slot, or pricing label.
 */
export function matchesBatchLookup(row, query, { slotLabel = '', pricingLabel = '' } = {}) {
  const raw = String(query || '').trim().toLowerCase();
  if (!raw) return true;
  if (!row || typeof row !== 'object') return false;
  const tokens = raw.split(/\s+/).filter(Boolean);
  if (!tokens.length) return true;
  const haystack = [
    row.name,
    row.cardName,
    row.setName,
    row.expansionName,
    row.setCode,
    row.collectorNumber,
    row.number,
    row.language,
    row.condition,
    row.finish,
    row.rarity,
    row.location,
    slotLabel,
    pricingLabel,
  ]
    .filter((v) => v != null && String(v).trim() !== '')
    .join(' ')
    .toLowerCase();
  return tokens.every((tok) => haystack.includes(tok));
}
