import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { allSelected, selectionState, selectRows } from './pricer-ui.js';

test('selectRows and selectionState span all matching filtered rows across pages', () => {
  const view = Array.from({ length: 139 }, (_, i) => ({ id: `l_${i + 1}` }));
  const firstPage = view.slice(0, 40);

  let selected = new Set();
  assert.equal(selectionState(selected, view), 'none');

  // Selecting only the first page leaves the full filtered view partially selected.
  selected = selectRows(selected, firstPage, true);
  assert.equal(selected.size, 40);
  assert.equal(selectionState(selected, view), 'some');
  assert.equal(allSelected(selected, view), false);

  // Toggling select-all on the full view selects every matching row across all pages.
  selected = selectRows(selected, view, true);
  assert.equal(selected.size, 139);
  assert.equal(selectionState(selected, view), 'all');
  assert.equal(allSelected(selected, view), true);

  // Unchecking clears every matching row across all pages.
  selected = selectRows(selected, view, false);
  assert.equal(selected.size, 0);
  assert.equal(selectionState(selected, view), 'none');
});

test('InventoryBoard header checkbox selects all matching view() rows, not just pageEntries()', () => {
  const src = readFileSync(new URL('../inventory/InventoryBoard.jsx', import.meta.url), 'utf8');
  assert.match(src, /const viewSelectionState = createMemo\(\(\) => selectionState\(selected\(\), view\(\)\)\)/);
  assert.match(src, /onChange=\{\(event\) => setSelected\(selectRows\(selected\(\), view\(\), event\.target\.checked\)\)\}/);
  assert.doesNotMatch(src, /selectRows\(selected\(\), pageEntries\(\)/);
  assert.doesNotMatch(src, /selectionState\(selected\(\), pageEntries\(\)\)/);
});
