import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const source = readFileSync(new URL('./auth-warm.js', import.meta.url), 'utf8')
  .replace("import { AUTH_CARDS, cardPicture } from '@market/auth-cards.js';", 'const AUTH_CARDS = []; const cardPicture = (name) => name;');
const { mayWarm, warmPictures } = await import(`data:text/javascript,${encodeURIComponent(source)}`);

test('nothing is fetched ahead on data saver or a slow connection', () => {
  assert.equal(mayWarm({ saveData: true, effectiveType: '4g' }), false);
  for (const effectiveType of ['slow-2g', '2g', '3g']) assert.equal(mayWarm({ effectiveType }), false, effectiveType);
  assert.equal(mayWarm({ effectiveType: '4g' }), true);
  assert.equal(mayWarm(null), true);
});

test('pictures come one at a time, and a missing one does not stop the rest', async () => {
  let open = 0;
  const seen = [];
  await warmPictures(['a', 'b', 'c'], async (name) => {
    open += 1;
    assert.equal(open, 1);
    seen.push(name);
    await Promise.resolve();
    open -= 1;
    if (name === 'b') throw new Error('404');
  });
  assert.deepEqual(seen, ['a', 'b', 'c']);
});
