/**
 * Pure client-side narrowing for satellite-TCG suggest rows while the next
 * server page is in flight: typing `039` -> `039 v` -> `039 vet` refines the
 * already-fetched rows on the same frame (0 ms) without blanking the list.
 *
 * Every token is matched against a row's own fields — name, set, number — and
 * never against them glued together, so a token cannot be "found" by straddling
 * two fields. Collector numbers are matched by value, not by spelling: the
 * printed `199/165` answers `199`, `165` and `199/165`, and a zero-padded `039`
 * answers `39` the same way round.
 */

/** Marks that join the inside of a word, so `OP-01` stays the one token `op01`. */
const JOINERS = /[-_\u00ad'’`^"]/g;

/** Lowercase, unaccented, punctuation-free; letters of any script survive. */
function normalize(text) {
  return String(text || '')
    .normalize('NFD')
    .replace(/\p{M}/gu, '')
    .toLowerCase()
    .replace(JOINERS, '')
    .replace(/[^\p{L}\p{N}/]+/gu, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

/** The collector-number spellings a value answers to: `039` → `039`, `39`. */
function numericForms(value) {
  const parts = String(value).split('/').map((part) => part.trim()).filter(Boolean);
  if (!parts.length || !parts.every((part) => /^\d+$/.test(part))) return null;
  const bare = (part) => part.replace(/^0+(?=\d)/, '');
  const out = new Set();
  if (parts.length === 1) {
    out.add(parts[0]);
    out.add(bare(parts[0]));
    return out;
  }
  // `n/m` answers to `n/m` itself and to a row that stores only its numerator,
  // never to another card of the same set that merely shares the `m`.
  out.add(parts.join('/'));
  out.add(parts.map(bare).join('/'));
  out.add(parts[0]);
  out.add(bare(parts[0]));
  return out;
}

function tokenMatchesField(token, field) {
  if (!token || !field) return false;
  if (field.includes(token)) return true;
  const wanted = numericForms(token);
  const held = numericForms(field);
  if (!wanted || !held) return false;
  for (const form of wanted) {
    if (held.has(form)) return true;
  }
  return false;
}

export function satelliteQueryTokens(query) {
  const out = [];
  for (const token of normalize(query).split(/\s+/)) {
    if (token && !out.includes(token)) out.push(token);
  }
  return out;
}

export function filterSatelliteRows(rows, query) {
  const tokens = satelliteQueryTokens(query);
  if (!tokens.length || !Array.isArray(rows) || !rows.length) return [];
  return rows.filter((row) => {
    const fields = [row?.name, row?.set, row?.number].map(normalize).filter(Boolean);
    if (!fields.length) return false;
    return tokens.every((token) => fields.some((field) => tokenMatchesField(token, field)));
  });
}
