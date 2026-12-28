import test from 'node:test';
import assert from 'node:assert/strict';

const { fetchCard } = await import('./api.js');

/**
 * A card-page network answered on the next macrotask, so two reads made in the
 * same tick really overlap. A test counts only its own card: a read left behind
 * by a failing expectation is issued once the stub of the next test is already
 * installed.
 */
function stubNetwork(delayMs = 20) {
  const urls = [];
  const previous = globalThis.fetch;
  globalThis.fetch = async (url) => {
    urls.push(String(url));
    const cardId = new URL(url).searchParams.get('cardId');
    await new Promise((resolve) => { setTimeout(resolve, delayMs); });
    return new Response(JSON.stringify({ card: { id: cardId, name: 'Umbreon' }, game: 'pokemon' }), {
      status: 200,
      headers: { 'content-type': 'application/json', etag: `W/${urls.length}` },
    });
  };
  const asked = (id) => urls.filter((url) => url.includes(`cardId=${id}`));
  return { asked, restore: () => { globalThis.fetch = previous; } };
}

test('an onUpdate card-page read adopts the plain read already in flight for the same card', async (t) => {
  const { asked, restore } = stubNetwork();
  t.after(restore);

  // router.js `preloadCard`: the plain read. Card.jsx mounts a moment later and
  // asks for the same card, and only `cardInflight` knows the two are the same
  // card — their URLs may differ by the slug, so local-read cannot join them.
  const preload = fetchCard('282352', { lang: 'en', slug: '', includeOffers: false });
  const desk = fetchCard('282352', {
    lang: 'en',
    slug: 'umbreon-282352',
    includeOffers: false,
    onUpdate: () => assert.fail('the adopted read answers once, through the promise'),
  });

  assert.equal(desk, preload, 'the desk must await the request in flight, not start a second one');
  const [page] = await Promise.all([preload, desk]);
  assert.equal(page.card.id, '282352');
  assert.deepEqual(asked('282352'), ['https://api.pokoin.com/api/marketplace-card-page?cardId=282352&lang=en']);
});

test('a plain card-page read still never adopts an onUpdate one', async (t) => {
  const { asked, restore } = stubNetwork();
  t.after(restore);

  // An onUpdate read may answer with a copy far older than FRESH_MS, so it is
  // never handed to a caller that has to show a fresh page. The two reads stay
  // their own promises; one URL is still fetched once, which local-read joins.
  const desk = fetchCard('299999', { lang: 'en', includeOffers: false, onUpdate: () => {} });
  const peek = fetchCard('299999', { lang: 'en', includeOffers: false });

  assert.notEqual(peek, desk);
  await Promise.all([desk, peek]);
  assert.equal(asked('299999').length, 1, 'one request for the one URL both reads ask');
});
