/**
 * Pure client-side narrowing for satellite-TCG suggest rows while the next
 * server page is in flight: typing `039` -> `039 v` -> `039 vet` refines the
 * already-fetched rows on the same frame (0 ms) without blanking the list.
 */

function normalize(text) {
  return String(text || '').toLowerCase().replace(/-/g, '');
}

export function satelliteQueryTokens(query) {
  const out = [];
  for (const part of String(query || '').trim().split(/\s+/)) {
    const token = part.toLowerCase().replace(/[^a-z0-9]/g, '');
    if (token && !out.includes(token)) out.push(token);
  }
  return out;
}

export function filterSatelliteRows(rows, query) {
  const tokens = satelliteQueryTokens(query);
  if (!tokens.length || !Array.isArray(rows) || !rows.length) return [];
  return rows.filter((row) => {
    const haystack = `${normalize(row.name)} ${normalize(row.set)} ${normalize(row.number)}`;
    return tokens.every((token) => haystack.includes(token));
  });
}
