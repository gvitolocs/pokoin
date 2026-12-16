/**
 * Shared multi-condition / condition-range filter helpers for Scan Desk and
 * MyPokoin Live Listings.
 *
 * Canonical Pokoin condition scale (best → worst):
 *   NM → SP → MP → PL → Poor
 *
 * Convention:
 * - An empty array `[]` (or selecting all 5 grades) means "no filter / any condition".
 * - A non-empty subset (1..4 grades) filters strictly to those canonical grades.
 */

export const CONDITION_GRADES = Object.freeze(['NM', 'SP', 'MP', 'PL', 'Poor']);

const GRADE_BY_ALIAS = Object.freeze({
  NM: 'NM',
  M: 'NM',
  MINT: 'NM',
  NEARMINT: 'NM',
  'NEAR MINT': 'NM',
  SP: 'SP',
  LP: 'SP',
  EX: 'SP',
  EXCELLENT: 'SP',
  SLIGHTLYPLAYED: 'SP',
  'SLIGHTLY PLAYED': 'SP',
  LIGHTLYPLAYED: 'SP',
  'LIGHTLY PLAYED': 'SP',
  MP: 'MP',
  GD: 'MP',
  GOOD: 'MP',
  MODERATELYPLAYED: 'MP',
  'MODERATELY PLAYED': 'MP',
  PL: 'PL',
  HP: 'PL',
  PLAYED: 'PL',
  HEAVILYPLAYED: 'PL',
  'HEAVILY PLAYED': 'PL',
  'LP-PL': 'PL',
  POOR: 'Poor',
  PO: 'Poor',
  D: 'Poor',
  DMG: 'Poor',
  DAMAGED: 'Poor',
});

const GRADE_TONE = Object.freeze({
  NM: 'nm',
  SP: 'sp',
  MP: 'mp',
  PL: 'pl',
  Poor: 'poor',
});

const GRADE_LABEL = Object.freeze({
  NM: 'Near Mint',
  SP: 'Slightly Played',
  MP: 'Moderately Played',
  PL: 'Played',
  Poor: 'Poor',
});

/** Map any stored condition string/alias to a canonical Pokoin grade, or '' if unknown. */
export function normalizeConditionGrade(raw) {
  const key = String(raw || '').trim().toUpperCase();
  if (!key) return '';
  return GRADE_BY_ALIAS[key] || '';
}

/** CSS tone token (`nm`, `sp`, `mp`, `pl`, `poor`) for a grade. */
export function conditionGradeTone(grade) {
  const canonical = normalizeConditionGrade(grade);
  return GRADE_TONE[canonical] || 'nm';
}

/** Full English name for tooltips and ARIA labels. */
export function conditionGradeLabel(grade) {
  const canonical = normalizeConditionGrade(grade);
  return GRADE_LABEL[canonical] || String(grade || '');
}

/**
 * Normalize a condition selection (Array, Set, or single string) into a canonical
 * ordered array of grades. Empty array `[]` means "all conditions" (filter inactive).
 * Selecting all 5 grades also collapses to `[]` so the UI never shows a no-op filter.
 */
export function normalizeConditionSelection(input) {
  if (!input) return [];
  const rawList = typeof input === 'string'
    ? [input]
    : (input instanceof Set ? [...input] : (Array.isArray(input) ? input : []));
  const picked = new Set();
  for (const entry of rawList) {
    const grade = normalizeConditionGrade(entry);
    if (grade) picked.add(grade);
  }
  if (!picked.size || picked.size >= CONDITION_GRADES.length) return [];
  return CONDITION_GRADES.filter((grade) => picked.has(grade));
}

/** True when the filter actively narrows rows to a proper subset of grades. */
export function isConditionFilterActive(selected) {
  const norm = normalizeConditionSelection(selected);
  return norm.length > 0 && norm.length < CONDITION_GRADES.length;
}

/**
 * Toggle one grade pill:
 * - When currently unfiltered (`[]`), clicking a grade narrows directly to `[grade]`.
 * - Otherwise toggles `grade` in/out; removing the last grade or filling all 5 resets to `[]`.
 */
export function toggleConditionGrade(selected, grade) {
  const canonical = normalizeConditionGrade(grade);
  if (!canonical) return normalizeConditionSelection(selected);
  const current = normalizeConditionSelection(selected);
  if (!current.length) return [canonical];
  const next = new Set(current);
  if (next.has(canonical)) next.delete(canonical);
  else next.add(canonical);
  return normalizeConditionSelection(next);
}

/**
 * Select an inclusive contiguous range between two grades (in either order),
 * e.g. `selectConditionRange('NM', 'MP')` → `['NM', 'SP', 'MP']`.
 * Spanning the full scale (`NM..Poor`) collapses to `[]` (no filter).
 */
export function selectConditionRange(fromGrade, toGrade) {
  const i = CONDITION_GRADES.indexOf(normalizeConditionGrade(fromGrade));
  const j = CONDITION_GRADES.indexOf(normalizeConditionGrade(toGrade));
  if (i < 0 || j < 0) return [];
  const lo = Math.min(i, j);
  const hi = Math.max(i, j);
  if (lo === 0 && hi === CONDITION_GRADES.length - 1) return [];
  return CONDITION_GRADES.slice(lo, hi + 1);
}

/** Range endpoints (0..4) for a dual-thumb range track and summary formatting. */
export function conditionRangeBounds(selected) {
  const norm = normalizeConditionSelection(selected);
  if (!norm.length) {
    return { fromIdx: 0, toIdx: CONDITION_GRADES.length - 1, isContiguous: true, isAll: true };
  }
  const indices = norm.map((g) => CONDITION_GRADES.indexOf(g));
  const fromIdx = indices[0];
  const toIdx = indices[indices.length - 1];
  const isContiguous = (toIdx - fromIdx + 1) === indices.length;
  return { fromIdx, toIdx, isContiguous, isAll: false };
}

/** Compact label for the trigger pill: `"Any condition"`, `"NM"`, `"NM–MP"`, or `"NM, PL"`. */
export function conditionFilterSummary(selected, { emptyLabel = 'Any condition' } = {}) {
  const norm = normalizeConditionSelection(selected);
  if (!norm.length) return emptyLabel;
  if (norm.length === 1) return norm[0];
  const { fromIdx, toIdx, isContiguous } = conditionRangeBounds(norm);
  if (isContiguous) return `${CONDITION_GRADES[fromIdx]}–${CONDITION_GRADES[toIdx]}`;
  return norm.join(', ');
}

/** True when a row's condition passes the active selection. */
export function matchesConditionFilter(row, selected) {
  const norm = normalizeConditionSelection(selected);
  if (!norm.length) return true;
  const rowGrade = normalizeConditionGrade(row?.condition || 'NM') || 'NM';
  return norm.includes(rowGrade);
}

/** Per-grade row counts across a queue or listing book (always keys all 5 grades). */
export function countByConditionGrade(rows) {
  const counts = { NM: 0, SP: 0, MP: 0, PL: 0, Poor: 0 };
  for (const row of (Array.isArray(rows) ? rows : [])) {
    const grade = normalizeConditionGrade(row?.condition || 'NM') || 'NM';
    counts[grade] += 1;
  }
  return counts;
}
