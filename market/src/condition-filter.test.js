import assert from 'node:assert/strict';
import test from 'node:test';

import {
  CONDITION_GRADES,
  conditionFilterSummary,
  conditionRangeBounds,
  countByConditionGrade,
  isConditionFilterActive,
  matchesConditionFilter,
  normalizeConditionGrade,
  normalizeConditionSelection,
  selectConditionRange,
  toggleConditionGrade,
} from './condition-filter.js';

test('normalizes Pokoin, CardTrader, and Cardmarket condition aliases', () => {
  assert.equal(normalizeConditionGrade('NM'), 'NM');
  assert.equal(normalizeConditionGrade('Near Mint'), 'NM');
  assert.equal(normalizeConditionGrade('M'), 'NM');
  assert.equal(normalizeConditionGrade('LP'), 'SP');
  assert.equal(normalizeConditionGrade('ex'), 'SP');
  assert.equal(normalizeConditionGrade('MP'), 'MP');
  assert.equal(normalizeConditionGrade('HP'), 'PL');
  assert.equal(normalizeConditionGrade('Played'), 'PL');
  assert.equal(normalizeConditionGrade('PO'), 'Poor');
  assert.equal(normalizeConditionGrade('DMG'), 'Poor');
  assert.equal(normalizeConditionGrade(''), '');
});

test('selection normalization orders canonically and collapses full 5-grade set to []', () => {
  assert.deepEqual(normalizeConditionSelection(['Poor', 'NM', 'SP']), ['NM', 'SP', 'Poor']);
  assert.deepEqual(normalizeConditionSelection(CONDITION_GRADES), []);
  assert.equal(isConditionFilterActive([]), false);
  assert.equal(isConditionFilterActive(['NM', 'SP']), true);
});

test('toggling a grade from unfiltered narrows directly to that grade, then adds/removes', () => {
  const s1 = toggleConditionGrade([], 'SP');
  assert.deepEqual(s1, ['SP']);
  const s2 = toggleConditionGrade(s1, 'MP');
  assert.deepEqual(s2, ['SP', 'MP']);
  const s3 = toggleConditionGrade(s2, 'SP');
  assert.deepEqual(s3, ['MP']);
  const s4 = toggleConditionGrade(s3, 'MP');
  assert.deepEqual(s4, []);
});

test('range selection and summary formatting handle single, contiguous, split, and full ranges', () => {
  assert.deepEqual(selectConditionRange('SP', 'PL'), ['SP', 'MP', 'PL']);
  assert.deepEqual(selectConditionRange('PL', 'SP'), ['SP', 'MP', 'PL']);
  assert.deepEqual(selectConditionRange('NM', 'Poor'), []);

  assert.equal(conditionFilterSummary([]), 'Any condition');
  assert.equal(conditionFilterSummary([], { emptyLabel: 'Cond' }), 'Cond');
  assert.equal(conditionFilterSummary(['NM']), 'NM');
  assert.equal(conditionFilterSummary(['NM', 'SP', 'MP']), 'NM–MP');
  assert.equal(conditionFilterSummary(['NM', 'PL']), 'NM, PL');

  assert.deepEqual(conditionRangeBounds(['SP', 'MP', 'PL']), { fromIdx: 1, toIdx: 3, isContiguous: true, isAll: false });
  assert.deepEqual(conditionRangeBounds(['NM', 'PL']), { fromIdx: 0, toIdx: 3, isContiguous: false, isAll: false });
  assert.deepEqual(conditionRangeBounds([]), { fromIdx: 0, toIdx: 4, isContiguous: true, isAll: true });
});

test('matchesConditionFilter and countByConditionGrade handle aliases and defaults', () => {
  const rows = [
    { condition: 'NM' },
    { condition: 'LP' },
    { condition: 'MP' },
    { condition: 'HP' },
    { condition: 'PO' },
    {},
  ];
  assert.deepEqual(countByConditionGrade(rows), { NM: 2, SP: 1, MP: 1, PL: 1, Poor: 1 });
  assert.equal(matchesConditionFilter({ condition: 'LP' }, ['NM', 'SP']), true);
  assert.equal(matchesConditionFilter({ condition: 'HP' }, ['NM', 'SP']), false);
  assert.equal(matchesConditionFilter({ condition: 'PO' }, []), true);
});
