import test from 'node:test';
import assert from 'node:assert/strict';
import { soldGraphHoverRows } from './sold-graph.js';

test('soldGraphHoverRows carries forward last sold price on days without a sale', () => {
  const series = [
    {
      key: 'picked',
      label: 'NM · JP',
      kind: 'sold',
      picked: true,
      days: [
        { day: '2026-12-10', value: 120 },
        { day: '2026-12-14', value: 135 },
      ],
    },
  ];
  const opts = {
    formatValue: (v) => `${v} PKN`,
    formatDay: (d) => d.slice(5),
  };

  // Exact sale day
  const onSale = soldGraphHoverRows(series, '2026-12-10', opts);
  assert.equal(onSale.rows[0].value, 120);
  assert.equal(onSale.rows[0].text, '120 PKN');

  // Gap day between sales carries the earlier sale price
  const inGap = soldGraphHoverRows(series, '2026-12-12', opts);
  assert.equal(inGap.rows[0].value, 120);
  assert.equal(inGap.rows[0].text, '120 PKN');

  // Day after last sale carries the last sale price instead of "no sale"
  const afterLast = soldGraphHoverRows(series, '2026-12-16', opts);
  assert.equal(afterLast.rows[0].value, 135);
  assert.equal(afterLast.rows[0].text, '135 PKN');

  // Day before first sale notes when sales start
  const beforeFirst = soldGraphHoverRows(series, '2026-12-05', opts);
  assert.equal(beforeFirst.rows[0].value, null);
  assert.equal(beforeFirst.rows[0].text, 'from 12-10');

  // Empty sold series still reports "no sale"
  const empty = soldGraphHoverRows([{ ...series[0], days: [] }], '2026-12-16', opts);
  assert.equal(empty.rows[0].value, null);
  assert.equal(empty.rows[0].text, 'no sale');
});
