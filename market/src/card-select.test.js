import test from 'node:test';
import assert from 'node:assert/strict';
import { applyCardSelect, bandHits, cardsForDragFromCatalog, selectionFromBand } from './card-select.js';
import { cardsReference } from './chat-listing.js';

test('multi-select drag builds a pile with held card first and every selected catalog card', () => {
  const c1 = { id: '255068', name: 'Crobat', set: 'Skyridge', image: '/img/1.webp' };
  const c2 = { id: '255069', name: 'Crobat', set: 'Skyridge JP', image: '/img/2.webp' };
  const c3 = { id: '255070', name: 'Crobat', set: 'Neo Revelation', image: '/img/3.webp' };
  const c4 = { id: '255071', name: 'Crobat', set: 'Skyridge Crystal', image: '/img/4.webp' };
  const catalog = new Map([c1, c2, c3, c4].map((c) => [c.id, c]));
  const selected = new Set(['255068', '255069', '255070', '255071']);

  const pile = cardsForDragFromCatalog(c4, selected, catalog);
  assert.equal(pile.length, 4);
  assert.equal(pile[0].id, '255071');
  assert.deepEqual(pile.map((c) => c.id), ['255071', '255068', '255069', '255070']);

  const ref = cardsReference(pile);
  assert.equal(ref.kind, 'cards');
  assert.equal(ref.cards.length, 4);
});

test('empty catalog degrades to single card (explaining why missing grid registration broke piles)', () => {
  const c4 = { id: '255071', name: 'Crobat', set: 'Skyridge Crystal' };
  const selected = new Set(['255068', '255069', '255070', '255071']);
  const pile = cardsForDragFromCatalog(c4, selected, new Map());
  assert.equal(pile.length, 1);
  assert.equal(pile[0].id, '255071');
});

test('marquee bandHits + Shift range selection work cleanly over ordered ids', () => {
  const rects = [
    { id: '1', left: 10, right: 110, top: 10, bottom: 150 },
    { id: '2', left: 120, right: 220, top: 10, bottom: 150 },
    { id: '3', left: 230, right: 330, top: 10, bottom: 150 },
    { id: '4', left: 340, right: 440, top: 10, bottom: 150 },
  ];
  const hits = bandHits(rects, { x0: 50, y0: 50, x1: 360, y1: 100 });
  assert.deepEqual(hits, ['1', '2', '3', '4']);
  assert.deepEqual([...selectionFromBand(new Set(), hits)], ['1', '2', '3', '4']);

  const step1 = applyCardSelect({ selected: new Set(), anchor: '' }, ['1', '2', '3', '4'], '2', { ctrl: true });
  const step2 = applyCardSelect(step1, ['1', '2', '3', '4'], '4', { shift: true });
  assert.deepEqual([...step2.selected], ['2', '3', '4']);
});
