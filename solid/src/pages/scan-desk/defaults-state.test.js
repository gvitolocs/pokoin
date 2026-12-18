import assert from 'node:assert/strict';
import test from 'node:test';

import { boxMenuItems, locationFieldState } from './defaults-state.js';

test('locationFieldState uses No location placeholder when off without a suggestion', () => {
  const off = locationFieldState({ location: '', suggestion: '' });
  assert.equal(off.off, true);
  assert.equal(off.placeholder, 'No location');

  const suggested = locationFieldState({ location: '', suggestion: 'etb-collection' });
  assert.equal(suggested.off, true);
  assert.equal(suggested.placeholder, 'etb-collection');

  const active = locationFieldState({ location: 'box1', suggestion: '' });
  assert.equal(active.off, false);
  assert.equal(active.placeholder, '');
});

test('boxMenuItems always leads with No location when clearing or browsing boxes', () => {
  const boxes = ['etb-collection', 'megaevoluzionietb', 'box1'];

  const empty = boxMenuItems(boxes, '', { currentLocation: '' });
  assert.deepEqual(
    empty.map((item) => [item.kind, item.value, item.label]),
    [
      ['none', '', 'No location'],
      ['box', 'etb-collection', 'etb-collection'],
      ['box', 'megaevoluzionietb', 'megaevoluzionietb'],
      ['box', 'box1', 'box1'],
    ],
  );

  const whenActive = boxMenuItems(boxes, 'box1', { currentLocation: 'box1' });
  assert.equal(whenActive[0].kind, 'none');
  assert.equal(whenActive[0].value, '');
  assert.equal(whenActive[0].label, 'No location');
  assert.equal(whenActive[1].value, 'box1');

  const typingNone = boxMenuItems(boxes, 'no loc', { currentLocation: '' });
  assert.deepEqual(typingNone, [{ kind: 'none', value: '', label: 'No location' }]);
});
