import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {
  ERA_FILE, buildEras, holdsWords, searchable, titleWords,
} from '../../scripts/export-tcg-eras.mjs';
import { TCG_ERA_CATALOG, matchTcgEra } from './tcg-eras.js';

// The Rust search reads a copy of the era table. A set moved or added in tcg-eras.js
// without `node scripts/export-tcg-eras.mjs` would leave the API on the old eras. New
// rows in suggest-sets.js do not fail here: the daily set export must not break CI.
const exported = JSON.parse(fs.readFileSync(ERA_FILE, 'utf8'));
const RERUN = 'run: node scripts/export-tcg-eras.mjs';

const holds = (era, words) => [...era.sets, ...era.products].some((set) => holdsWords(words, set))
  && !era.not.some((set) => holdsWords(words, set));

test('every catalogued set is in the exported era, and in no other', () => {
  for (const era of TCG_ERA_CATALOG) {
    for (const title of [...era.en, ...era.jp, ...era.cn]) {
      const words = titleWords(title).join(' ');
      if (!searchable(words)) continue;
      const found = exported.eras.filter((row) => holds(row, words)).map((row) => row.id);
      assert.deepEqual(found, [era.id], `${title} — ${RERUN}`);
    }
  }
});

test('every exported official set is still filed under its era', () => {
  for (const era of exported.eras) {
    const own = TCG_ERA_CATALOG.find((row) => row.id === era.id);
    assert.ok(own, `${era.id} — ${RERUN}`);
    const titles = new Set([...own.en, ...own.jp, ...own.cn].map((title) => titleWords(title).join(' ')));
    for (const set of era.sets) assert.ok(titles.has(set), `${era.id}: ${set} — ${RERUN}`);
  }
});

test('the typed era words are the ones the site reads', () => {
  const words = (table) => table.eras.map(({ id, title, pair, words: typed }) => ({ id, title, pair, typed }));
  assert.deepEqual(words(exported), words(buildEras()), RERUN);
});

test('the exported table answers the sets the search was missing', () => {
  const era = (id) => exported.eras.find((row) => row.id === id);
  for (const title of ['Noble Victories', 'Dark Explorers', 'BW Black Star Promos']) {
    assert.equal(matchTcgEra(title), 'Black & White');
    assert.ok(holds(era('Black & White'), titleWords(title).join(' ')), title);
  }
  // Longest title wins: XY's Evolutions is not Prismatic Evolutions.
  assert.ok(holds(era('XY'), 'evolutions'));
  assert.ok(!holds(era('XY'), 'prismatic evolutions'));
});
