import test from 'node:test';
import assert from 'node:assert/strict';

const {
  SUGGEST_PRELOAD_INFLIGHT,
  preloadSuggestThumbs,
  resetSuggestImages,
  suggestThumbCached,
} = await import('./suggest-images.js');

/** Every `img.src` the module set, so a test sees the URL it really asked for. */
function stubImages() {
  const images = [];
  const previous = globalThis.Image;
  globalThis.Image = class {
    constructor() {
      this.onload = null;
      this.onerror = null;
      images.push(this);
    }

    set src(value) {
      this.requested = value;
    }
  };
  return {
    urls: () => images.map((img) => img.requested),
    settle: () => images.forEach((img) => img.onload?.()),
    restore: () => { globalThis.Image = previous; },
  };
}

// `/card-images/*` answers with a 301 to cdn.pokoin.com, and CardArt paints the
// CDN URL: preloading the origin path pays the redirect and misses the entry the
// row then loads.
const ORIGIN = '/card-images/pokemon/282352_homepage.webp?v=7';
const CDN = 'https://cdn.pokoin.com/pokemon/282352_homepage.webp?v=7';

test('a preloaded thumb is asked at the CDN URL the row paints', (t) => {
  resetSuggestImages();
  const thumbs = stubImages();
  t.after(thumbs.restore);

  preloadSuggestThumbs([ORIGIN]);
  assert.deepEqual(thumbs.urls(), [CDN]);

  thumbs.settle();
  assert.equal(suggestThumbCached(ORIGIN), true, 'the cache answers for either spelling');
  assert.equal(suggestThumbCached(CDN), true);

  // The loaded thumb, under its other spelling, is not fetched again.
  preloadSuggestThumbs([ORIGIN, CDN]);
  assert.deepEqual(thumbs.urls(), [CDN]);
});

test('two spellings of one thumb are one request, and the queue stays bounded', (t) => {
  resetSuggestImages();
  const thumbs = stubImages();
  t.after(thumbs.restore);

  const rows = Array.from({ length: 30 }, (_, i) => `/card-images/pokemon/${2000 + i}_homepage.webp`);
  const absolute = rows.map((url) => `https://pokoin.com${url}`);
  const { queued } = preloadSuggestThumbs([...rows, ...absolute]);
  assert.equal(queued, rows.length, 'one entry per thumb, whatever spelling arrived');
  assert.equal(thumbs.urls().length, SUGGEST_PRELOAD_INFLIGHT, 'the in-flight cap holds while nothing loads');
});
