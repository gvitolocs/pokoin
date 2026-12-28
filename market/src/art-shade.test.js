import test from 'node:test';
import assert from 'node:assert/strict';

const { warmCardBucket, warmFullArtShade } = await import('./art-shade.js');

/** Every `img.src` this page sets, with the sampling Image standing in. */
function stubImages() {
  const loaded = [];
  const previous = globalThis.Image;
  globalThis.Image = class {
    constructor() {
      this.onload = null;
      this.onerror = null;
    }

    set src(value) {
      loaded.push({ value, cors: this.crossOrigin });
    }
  };
  return { loaded, restore: () => { globalThis.Image = previous; } };
}

// The suggest thumb is an unprefixed `/card-images/*` path, which the live zone
// answers with a 301 to cdn.pokoin.com. The tile paints the CDN URL, so a sample
// of the redirecting path is a second fetch of the same bytes.
const ORIGIN_THUMB = '/card-images/pokemon/282352_homepage.webp?v=7';
const CDN_THUMB = 'https://cdn.pokoin.com/pokemon/282352_homepage.webp?v=7';

test('warmCardBucket samples the CDN URL, not the redirecting /card-images path', (t) => {
  const { loaded, restore } = stubImages();
  t.after(restore);

  warmCardBucket('410001', ORIGIN_THUMB);
  assert.equal(loaded.length, 1);
  assert.equal(loaded[0].value, CDN_THUMB);
  assert.equal(loaded[0].cors, 'anonymous', 'canvas sampling still needs the CORS read of the CDN copy');
});

test('warmFullArtShade samples the CDN URL and never re-asks a warming card', (t) => {
  const { loaded, restore } = stubImages();
  t.after(restore);

  warmFullArtShade('410002', ORIGIN_THUMB);
  warmFullArtShade('410002', CDN_THUMB);
  assert.deepEqual(loaded.map((row) => row.value), [CDN_THUMB]);
});

test('a thumb with no sampling to do stays unloaded', (t) => {
  const { loaded, restore } = stubImages();
  t.after(restore);

  warmCardBucket('', ORIGIN_THUMB);
  warmCardBucket('not-a-card-id', ORIGIN_THUMB);
  warmCardBucket('410003', '');
  assert.deepEqual(loaded, []);
});
