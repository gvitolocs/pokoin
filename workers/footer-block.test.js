import test, { beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { footerBlockHtml } from './footer-block.js';
import {
  API_ORIGIN,
  FOOTER_SETS_TIMEOUT_MS,
  FOOTER_SETS_TTL_MS,
  clearFooterLatestSets,
  fetchFooterLatestSets,
  handleMarketplaceCardOgRequest,
  renderCardOgHtml,
} from './marketplace-card-og.js';
import {
  HUB_API_TIMEOUT_MS,
  catalogSeo,
  handleMarketplaceHubOgRequest,
  renderCatalogOgHtml,
  renderHubOgHtml,
} from './marketplace-hub-og.js';
import { footerLinks } from '../market/src/footer-links.js';
import { gameSwitcherGames, publicGamePath } from '../market/src/game.js';

/**
 * The footer block a crawler page ends with, and the pages that carry it. The
 * addresses are checked against `footerLinks` itself, so a row this file never
 * heard of is checked too, and against the One Piece list `docs/SEO.md` writes down.
 */

/** An answer of `/api/marketplace-expansion-page?hero=1&limit=6`, newest first. */
const HERO = [
  { name: 'Set Six', slug: 'set-six', expansionId: 61 },
  { name: 'Set Five', slug: 'set-five', expansionId: 60 },
  { name: 'Set Four', slug: 'set-four', expansionId: 59 },
  { name: 'Set Three', slug: 'set-three', expansionId: 58 },
  { name: 'Set Two', slug: 'set-two', expansionId: 57 },
  { name: 'Set One', slug: 'set-one', expansionId: 56 },
];

const GROUP_ORDER = ['browse', 'sets', 'games', 'marketplace'];

/** The two segments a game owns: only these take its slug, as in the app. */
const GAME_SCOPED = /^\/(?:marketplace|product)(?:\/|$)/;

const CRAWLER = { 'user-agent': 'Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)' };

/** The read keeps its answer between pages, so no test starts on another's memory. */
beforeEach(() => clearFooterLatestSets());

function escapeHtml(value) {
  return String(value || '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

/**
 * What the block of one game has to hold, read out of the module: the same rows in
 * the same order, each address as the app would write it for that game.
 */
function expectedNavs(game) {
  const out = footerLinks({ lang: 'en', game, signedIn: false, signInTo: '', latestSets: HERO });
  const sections = GROUP_ORDER.map((id) => {
    const group = out.groups.find((row) => row.id === id);
    return { title: group.title, links: group.links, asIs: id === 'games' };
  });
  sections.push(
    { title: 'Buyer safety', links: out.safety, asIs: false },
    { title: 'Legal', links: out.legal, asIs: false },
  );
  return sections.map((section) => ({
    label: section.title,
    heading: section.title,
    rows: section.links
      .filter((row) => !row.slot && row.to)
      .map((row) => [
        section.asIs || !GAME_SCOPED.test(row.to) ? row.to : publicGamePath(row.to, game),
        escapeHtml(row.label),
      ]),
  }));
}

/** The navs of a block, each with its heading and its rows. */
function navs(html) {
  return [...html.matchAll(/<nav aria-label="([^"]*)">([\s\S]*?)<\/nav>/g)].map((match) => ({
    label: match[1],
    heading: (match[2].match(/<h2>([^<]*)<\/h2>/) || [])[1] || '',
    rows: [...match[2].matchAll(/<li><a href="([^"]*)">([\s\S]*?)<\/a><\/li>/g)]
      .map((row) => [row[1], row[2]]),
  }));
}

function block(options = {}) {
  return footerBlockHtml({ lang: 'en', game: 'pokemon', ...options });
}

function hrefs(html, label) {
  return (navs(html).find((nav) => nav.label === label) || { rows: [] }).rows.map(([href]) => href);
}

/**
 * Answers the API with `routes` (a `path fragment` → status/body table) and returns
 * every address that was asked, so a test can count the requests of one page.
 */
async function withApi(routes, run) {
  const asked = [];
  const real = globalThis.fetch;
  globalThis.fetch = async (url, init = {}) => {
    const address = String(url);
    asked.push({ address, headers: init.headers || {} });
    const hit = Object.entries(routes).find(([fragment]) => address.includes(fragment));
    if (!hit) throw new Error(`unasked for: ${address}`);
    const [status, body] = hit[1];
    if (status === 0) throw new Error(`${address} refused`);
    return new Response(typeof body === 'string' ? body : JSON.stringify(body), {
      status,
      headers: { 'content-type': 'application/json' },
    });
  };
  try {
    return await run(asked);
  } finally {
    globalThis.fetch = real;
  }
}

/** The addresses of one read kind among those a page asked. */
function askedFor(asked, fragment) {
  return asked.map((row) => row.address).filter((address) => address.includes(fragment));
}

const POKEMON_CARD = {
  game: 'pokemon',
  card: { id: '123', name: 'Charizard', set: 'Base Set' },
  seo: { canonicalPath: '/marketplace/en/cards/123/charizard' },
};

const ONE_PIECE_CARD = {
  game: 'one_piece',
  card: { id: '999', name: 'Monkey D. Luffy', set: 'Romance Dawn' },
  seo: { canonicalPath: '/one-piece/marketplace/en/cards/999/monkey-d-luffy' },
};

test('the block is the four columns, then the safety and the legal rows', () => {
  assert.deepEqual(navs(block({ latestSets: HERO })).map((nav) => nav.label), [
    'Browse Pokémon cards',
    'Latest Pokémon sets',
    'Trading card games',
    'Marketplace',
    'Buyer safety',
    'Legal',
  ]);
});

test('every column stands on its own heading and on rows that carry both', () => {
  const html = block({ latestSets: HERO });
  for (const nav of navs(html)) {
    assert.equal(nav.heading, nav.label, `heading of ${nav.label}`);
    assert.ok(nav.rows.length, `${nav.label} shows no row`);
    for (const [href, label] of nav.rows) {
      assert.ok(href, `${nav.label} holds a row without an address`);
      assert.ok(label, `${href} holds a row without a label`);
    }
  }
  assert.doesNotMatch(html, /<li>\s*<\/li>/);
});

test('the block carries no account row, no sign-in and no cookie action', () => {
  const html = block({ latestSets: HERO });
  assert.doesNotMatch(html, /Account|Sign in|\/mypokoin\b(?!\/safe)|Orders|Wallet/);
  assert.doesNotMatch(html, /Cookie settings|cookie-settings/);
});

test('the block carries no icon, no class, no style, no script and no profile', () => {
  const html = block({ latestSets: HERO });
  assert.doesNotMatch(html, /class=|style="|<script|<style|<svg|<img/);
  assert.doesNotMatch(html, /youtube|twitter|x\.com/);
});

test('the block is the module’s rows with the game rule on their addresses', () => {
  for (const game of ['pokemon', 'one_piece', 'magic']) {
    assert.deepEqual(navs(block({ game, latestSets: HERO })), expectedNavs(game), `the block of ${game}`);
  }
});

test('a label with an ampersand, a bracket and a quote is escaped, and so is an address', () => {
  const nasty = 'Furina & A <i> "C" \'s';
  const html = block({ latestSets: [{ name: nasty, slug: 'gifts&gifts', expansionId: 4 }] });
  assert.ok(
    html.includes('<a href="/marketplace/sets/gifts&amp;gifts">Furina &amp; A &lt;i&gt; &quot;C&quot; &#39;s</a>'),
    html.slice(0, 500),
  );
  assert.ok(html.includes('<a href="/invite">Invite &amp; Ambassadors</a>'));
});

test('a One Piece page carries the One Piece addresses and nothing Pokémon’s', () => {
  const html = block({ game: 'one_piece', latestSets: [{ name: 'Alpha', slug: 'alpha', expansionId: 9 }] });
  assert.deepEqual(hrefs(html, 'Browse One Piece cards'), ['/one-piece/marketplace/sets']);
  assert.deepEqual(hrefs(html, 'Latest One Piece sets'), [
    '/one-piece/marketplace/sets/alpha',
    '/one-piece/marketplace/sets',
  ]);
  assert.deepEqual(hrefs(html, 'Marketplace'), [
    '/one-piece/marketplace',
    '/cardgts',
    '/one-piece/marketplace/competitive',
    '/invite',
    '/about',
  ]);
  assert.deepEqual(hrefs(html, 'Buyer safety'), ['/protection', '/mypokoin/safe', '/flex']);
  assert.deepEqual(hrefs(html, 'Legal'), ['/privacy', '/sitemap', '/contact']);
  // The game column is the switcher’s own list, so no address takes the slug twice.
  assert.deepEqual(hrefs(html, 'Trading card games'), gameSwitcherGames().map(
    (row) => (row.slug ? `/${row.slug}/marketplace` : '/marketplace'),
  ));
  const every = navs(html).flatMap((nav) => nav.rows.map(([href]) => href));
  assert.deepEqual(
    every.filter((href) => /news|eras|artists|rarities|languages|guides/.test(href)),
    [],
    JSON.stringify(every),
  );
});

test('a Pokémon page offers the seven browse hubs and News', () => {
  assert.deepEqual(hrefs(block(), 'Browse Pokémon cards'), [
    '/marketplace/en/pokemon',
    '/marketplace/sets',
    '/marketplace/eras',
    '/marketplace/en/artists',
    '/marketplace/en/rarities',
    '/marketplace/en/languages',
    '/marketplace/en/guides',
    '/news',
  ]);
});

test('the set column without an answer keeps only its way out', () => {
  assert.deepEqual(navs(block({ latestSets: [] })).find((nav) => nav.label === 'Pokémon sets').rows, [
    ['/marketplace/sets', 'All Pokémon sets'],
  ]);
});

test('the set column shows the six rows of an answer, in its order', () => {
  const sets = navs(block({ latestSets: HERO })).find((nav) => nav.label === 'Latest Pokémon sets');
  assert.deepEqual(sets.rows.map(([href]) => href), [
    ...HERO.map((row) => `/marketplace/sets/${row.slug}`),
    '/marketplace/sets',
  ]);
  assert.deepEqual(sets.rows.map(([, label]) => label), [...HERO.map((row) => row.name), 'All Pokémon sets']);
});

test('a card page ends with the block of its game and its sets', () => {
  const payload = {
    title: 'Charizard · Base Set',
    name: 'Charizard',
    cardId: '123',
    path: '/marketplace/en/cards/123/charizard',
    language: 'en',
    game: 'pokemon',
    latestSets: HERO,
  };
  const html = renderCardOgHtml(payload);
  assert.ok(html.endsWith(`${footerBlockHtml({ lang: 'en', game: 'pokemon', latestSets: HERO })}\n</body>\n</html>`));
  assert.ok(html.includes('<h1>Charizard</h1>'));
});

test('a card page whose sets did not land still ends with the block', () => {
  const html = renderCardOgHtml({
    title: 'Charizard · Base Set',
    name: 'Charizard',
    cardId: '123',
    path: '/marketplace/en/cards/123/charizard',
    language: 'en',
    game: 'pokemon',
  });
  assert.ok(html.endsWith(`${footerBlockHtml({ lang: 'en', game: 'pokemon', latestSets: [] })}\n</body>\n</html>`));
  assert.deepEqual(hrefs(html, 'Pokémon sets'), ['/marketplace/sets']);
});

test('both hub pages end with the block, and a body that is not a card does not', () => {
  const hub = renderHubOgHtml(
    { language: 'en', kind: 'pokemon', slug: 'charizard' },
    [{ id: '9', name: 'Charizard', canonicalPath: '/marketplace/en/cards/9/charizard' }],
    '',
    { latestSets: HERO },
  );
  assert.ok(hub.endsWith(`${footerBlockHtml({ lang: 'en', game: '', latestSets: HERO })}\n</body>\n</html>`));

  const catalog = renderCatalogOgHtml(
    catalogSeo({ kind: 'sets', game: 'one_piece', language: 'en', slug: '' }),
    [],
    '',
    { game: 'one_piece', latestSets: [] },
  );
  assert.ok(catalog.endsWith(`${footerBlockHtml({ lang: 'en', game: 'one_piece', latestSets: [] })}\n</body>\n</html>`));
  assert.ok(catalog.includes('<a href="/one-piece/marketplace/sets">All One Piece sets</a>'));

  const stub = renderCardOgHtml({ title: 'A card', path: '/marketplace/en/cards/123', language: 'en' });
  assert.equal(stub.includes('<footer>'), false);
});

test('a card page reads the newest sets of its own game, once', async () => {
  await withApi(
    {
      '/api/marketplace-card-page': [200, ONE_PIECE_CARD],
      '/api/marketplace-expansion-page': [200, { expansions: HERO }],
    },
    async (asked) => {
      const response = await handleMarketplaceCardOgRequest(
        new Request('https://pokoin.com/one-piece/marketplace/en/cards/999/monkey-d-luffy', { headers: CRAWLER }),
        {},
        {},
      );
      const html = await response.text();
      assert.equal(response.status, 200);
      assert.ok(html.endsWith(`${footerBlockHtml({ lang: 'en', game: 'one_piece', latestSets: HERO })}\n</body>\n</html>`));
      const sets = askedFor(asked, '/api/marketplace-expansion-page');
      assert.equal(sets.length, 1, JSON.stringify(sets));
      const url = new URL(sets[0]);
      assert.equal(url.origin, API_ORIGIN);
      assert.equal(url.pathname, '/api/marketplace-expansion-page');
      assert.equal(url.searchParams.get('hero'), '1');
      assert.equal(url.searchParams.get('limit'), '6');
      assert.equal(url.searchParams.get('game'), 'one_piece');
    },
  );
});

test('a Pokémon card page asks for the newest sets without a game', async () => {
  await withApi(
    {
      '/api/marketplace-card-page': [200, POKEMON_CARD],
      '/api/marketplace-expansion-page': [200, { expansions: HERO }],
    },
    async (asked) => {
      const response = await handleMarketplaceCardOgRequest(
        new Request('https://pokoin.com/marketplace/en/cards/123/charizard', { headers: CRAWLER }),
        {},
        {},
      );
      const html = await response.text();
      assert.ok(html.includes('<a href="/marketplace/sets/set-six">Set Six</a>'));
      const sets = askedFor(asked, '/api/marketplace-expansion-page');
      assert.equal(sets.length, 1, JSON.stringify(sets));
      assert.equal(new URL(sets[0]).searchParams.get('game'), null);
      assert.deepEqual(
        asked.map((row) => new URL(row.address).origin),
        [API_ORIGIN, API_ORIGIN],
      );
      assert.deepEqual(
        asked.map((row) => row.headers),
        asked.map(() => ({ Accept: 'application/json', 'User-Agent': 'pokoin-origin-og/1' })),
      );
    },
  );
});

test('a set read that fails still gives the card page, with the block and no set rows', async () => {
  await withApi(
    {
      '/api/marketplace-card-page': [200, POKEMON_CARD],
      '/api/marketplace-expansion-page': [500, { error: 'catalog unavailable' }],
    },
    async (asked) => {
      const response = await handleMarketplaceCardOgRequest(
        new Request('https://pokoin.com/marketplace/en/cards/123/charizard', { headers: CRAWLER }),
        {},
        {},
      );
      const html = await response.text();
      assert.equal(response.status, 200);
      assert.ok(html.endsWith(`${footerBlockHtml({ lang: 'en', game: 'pokemon', latestSets: [] })}\n</body>\n</html>`));
      assert.deepEqual(hrefs(html, 'Pokémon sets'), ['/marketplace/sets']);
      assert.equal(askedFor(asked, '/api/marketplace-expansion-page').length, 1);
    },
  );
});

test('a set read that answers something else than a list gives no set rows', async () => {
  await withApi(
    {
      '/api/marketplace-card-page': [200, POKEMON_CARD],
      '/api/marketplace-expansion-page': [200, { expansions: 'not a list' }],
    },
    async () => {
      const response = await handleMarketplaceCardOgRequest(
        new Request('https://pokoin.com/marketplace/en/cards/123/charizard', { headers: CRAWLER }),
        {},
        {},
      );
      const html = await response.text();
      assert.deepEqual(navs(html).map((nav) => nav.label), [
        'Browse Pokémon cards',
        'Pokémon sets',
        'Trading card games',
        'Marketplace',
        'Buyer safety',
        'Legal',
      ]);
    },
  );
});

test('the sets index hands a crawler the block, and reads the sets once', async () => {
  await withApi(
    {
      '/api/marketplace-expansion-page?limit=24': [200, { expansions: [{ name: 'Alpha', slug: 'alpha' }] }],
      '/api/marketplace-expansion-page?hero=1': [200, { expansions: HERO }],
    },
    async (asked) => {
      const response = await handleMarketplaceHubOgRequest(
        new Request('https://pokoin.com/marketplace/sets', { headers: CRAWLER }),
        {},
        {},
      );
      const html = await response.text();
      assert.equal(response.status, 200);
      assert.ok(html.endsWith(`${footerBlockHtml({ lang: 'en', game: '', latestSets: HERO })}\n</body>\n</html>`));
      assert.deepEqual(new URL(askedFor(asked, 'hero=1')[0]).searchParams.get('game'), null);
    },
  );
});

test('a set read that fails still gives the hub page, with the block and no set rows', async () => {
  await withApi(
    {
      '/api/marketplace-expansion-page?limit=24': [200, { expansions: [{ name: 'Alpha', slug: 'alpha' }] }],
      '/api/marketplace-expansion-page?hero=1': [0, ''],
    },
    async (asked) => {
      const response = await handleMarketplaceHubOgRequest(
        new Request('https://pokoin.com/marketplace/sets', { headers: CRAWLER }),
        {},
        {},
      );
      const html = await response.text();
      assert.equal(response.status, 200);
      assert.deepEqual(hrefs(html, 'Pokémon sets'), ['/marketplace/sets']);
      assert.equal(askedFor(asked, 'hero=1').length, 1);
    },
  );
});

test('a species hub ends with the block and reads the sets once', async () => {
  await withApi(
    {
      '/api/marketplace-search-page': [200, { cards: [{ id: '9', name: 'Charizard' }] }],
      '/api/marketplace-expansion-page': [200, { expansions: HERO }],
    },
    async (asked) => {
      const response = await handleMarketplaceHubOgRequest(
        new Request('https://pokoin.com/marketplace/en/pokemon/charizard', { headers: CRAWLER }),
        {},
        {},
      );
      const html = await response.text();
      assert.equal(response.status, 200);
      assert.ok(html.endsWith(`${footerBlockHtml({ lang: 'en', game: '', latestSets: HERO })}\n</body>\n</html>`));
      assert.equal(askedFor(asked, 'hero=1').length, 1);
    },
  );
});

test('a canonical redirect is no page, so it asks nothing', async () => {
  await withApi({}, async (asked) => {
    const response = await handleMarketplaceCardOgRequest(
      new Request('https://pokoin.com/one-piece/marketplace/cards/999/monkey-d-luffy', { headers: CRAWLER }),
      {},
      {},
    );
    assert.equal(response.status, 301);
    assert.equal(await response.text(), '');
    assert.deepEqual(asked, []);
  });
});

test('a card read that fails gives no page, and asks for no sets', async () => {
  await withApi(
    {
      '/api/marketplace-card-page': [0, ''],
      '/api/marketplace-expansion-page': [200, { expansions: HERO }],
    },
    async (asked) => {
      const response = await handleMarketplaceCardOgRequest(
        new Request('https://pokoin.com/marketplace/en/cards/123/charizard', { headers: CRAWLER }),
        {},
        {},
      );
      assert.equal(response.status, 503);
      assert.doesNotMatch(await response.text(), /<footer>|Buyer safety/);
      assert.deepEqual(askedFor(asked, '/api/marketplace-expansion-page'), []);
    },
  );
});

test('an unknown card gives no page, and asks for no sets', async () => {
  await withApi(
    {
      '/api/marketplace-card-page': [404, { error: 'no such card' }],
      '/api/marketplace-expansion-page': [200, { expansions: HERO }],
    },
    async (asked) => {
      const response = await handleMarketplaceCardOgRequest(
        new Request('https://pokoin.com/marketplace/en/cards/123/charizard', { headers: CRAWLER }),
        {},
        {},
      );
      assert.equal(response.status, 404);
      assert.doesNotMatch(await response.text(), /<footer>|Buyer safety/);
      assert.deepEqual(askedFor(asked, '/api/marketplace-expansion-page'), []);
    },
  );
});

test('a search address is not a worker page, so it carries no block', async () => {
  await withApi({}, async (asked) => {
    const card = await handleMarketplaceCardOgRequest(
      new Request('https://pokoin.com/marketplace/en/search?q=charizard', { headers: CRAWLER }),
      {},
      {},
    );
    const hub = await handleMarketplaceHubOgRequest(
      new Request('https://pokoin.com/marketplace/en/search?q=charizard', { headers: CRAWLER }),
      {},
      {},
    );
    assert.equal(card, null);
    assert.equal(hub, null);
    assert.deepEqual(asked, []);
  });
});

test('the set read asks the API the way the app does', async () => {
  await withApi({ '/api/marketplace-expansion-page': [200, { expansions: HERO }] }, async (asked) => {
    /** One answer, alone: the read keeps what it learned, so each call starts fresh. */
    const askedOne = async (game) => {
      clearFooterLatestSets();
      asked.length = 0;
      assert.deepEqual(await fetchFooterLatestSets(game), HERO, `the rows of ${game || 'the page'}`);
      assert.equal(asked.length, 1, `the read of ${game || 'the page'}`);
      return new URL(asked[0].address);
    };

    const onePiece = await askedOne('one_piece');
    assert.equal(onePiece.origin, API_ORIGIN);
    assert.equal(onePiece.pathname, '/api/marketplace-expansion-page');
    assert.equal(onePiece.searchParams.get('hero'), '1');
    assert.equal(onePiece.searchParams.get('limit'), '6');
    assert.equal(onePiece.searchParams.get('game'), 'one_piece');
    assert.deepEqual(asked[0].headers, { Accept: 'application/json', 'User-Agent': 'pokoin-origin-og/1' });
    assert.equal(
      (await askedOne('one-piece')).searchParams.get('game'),
      'one_piece',
      'a slug reaches the API as an id',
    );
    assert.equal((await askedOne('pokemon')).searchParams.get('game'), null);
    assert.equal(
      (await askedOne('')).searchParams.get('game'),
      null,
      'Pokémon is the answer the API gives without a game',
    );
  });
});

test('the set read takes a game-less answer for an unknown game, and an empty one for a bad body', async () => {
  await withApi({ '/api/marketplace-expansion-page': [200, { sets: [] }] }, async () => {
    assert.deepEqual(await fetchFooterLatestSets('not_a_game'), []);
  });
});

test('the set read waits no longer than the lookups of the page', () => {
  assert.equal(FOOTER_SETS_TIMEOUT_MS, HUB_API_TIMEOUT_MS);
});

test('a set read that never answers is cut off and gives no rows', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const real = globalThis.fetch;
  let aborted = false;
  globalThis.fetch = (url, init = {}) => new Promise((_resolve, reject) => {
    init.signal.addEventListener('abort', () => {
      aborted = true;
      reject(new Error('aborted'));
    });
  });
  try {
    const sets = fetchFooterLatestSets('one_piece');
    t.mock.timers.tick(FOOTER_SETS_TIMEOUT_MS);
    assert.deepEqual(await sets, []);
    assert.equal(aborted, true);
  } finally {
    globalThis.fetch = real;
    t.mock.timers.reset();
  }
});

/** A clock a test moves by hand, so ten minutes need not pass. */
function clocked(start = 0) {
  let at = start;
  return { now: () => at, advance: (ms) => { at += ms; } };
}

test('two reads in a row ask once and both answer the kept rows', async () => {
  await withApi({ '/api/marketplace-expansion-page': [200, { expansions: HERO }] }, async (asked) => {
    const clock = clocked();
    assert.deepEqual(await fetchFooterLatestSets('one_piece', { now: clock.now }), HERO);
    assert.deepEqual(await fetchFooterLatestSets('one_piece', { now: clock.now }), HERO);
    assert.equal(askedFor(asked, 'hero=1').length, 1, JSON.stringify(askedFor(asked, 'hero=1')));
  });
});

test('a read after the kept ten minutes asks again', async () => {
  await withApi({ '/api/marketplace-expansion-page': [200, { expansions: HERO }] }, async (asked) => {
    const clock = clocked();
    await fetchFooterLatestSets('one_piece', { now: clock.now });
    clock.advance(FOOTER_SETS_TTL_MS - 1);
    await fetchFooterLatestSets('one_piece', { now: clock.now });
    assert.equal(askedFor(asked, 'hero=1').length, 1, 'still inside the window');
    clock.advance(1);
    assert.deepEqual(await fetchFooterLatestSets('one_piece', { now: clock.now }), HERO);
    assert.equal(askedFor(asked, 'hero=1').length, 2, 'the window closed');
  });
});

test('a read that fails is not kept, so the next page asks again', async () => {
  await withApi({ '/api/marketplace-expansion-page': [500, { error: 'catalog unavailable' }] }, async (asked) => {
    const clock = clocked();
    assert.deepEqual(await fetchFooterLatestSets('one_piece', { now: clock.now }), []);
    assert.deepEqual(await fetchFooterLatestSets('one_piece', { now: clock.now }), []);
    assert.equal(askedFor(asked, 'hero=1').length, 2);
  });
});

test('an empty answer is not kept, so the next page asks again', async () => {
  await withApi({ '/api/marketplace-expansion-page': [200, { expansions: [] }] }, async (asked) => {
    const clock = clocked();
    assert.deepEqual(await fetchFooterLatestSets('one_piece', { now: clock.now }), []);
    assert.deepEqual(await fetchFooterLatestSets('one_piece', { now: clock.now }), []);
    assert.equal(askedFor(asked, 'hero=1').length, 2);
  });
});

test('two reads that start together each ask on their own, and a third asks for nothing', async () => {
  await withApi({ '/api/marketplace-expansion-page': [200, { expansions: HERO }] }, async (asked) => {
    const clock = clocked();
    const first = fetchFooterLatestSets('one_piece', { now: clock.now });
    const second = fetchFooterLatestSets('one_piece', { now: clock.now });
    assert.notEqual(first, second, 'a read on its way is not handed to another page');
    assert.deepEqual(await Promise.all([first, second]), [HERO, HERO]);
    assert.equal(askedFor(asked, 'hero=1').length, 2, JSON.stringify(askedFor(asked, 'hero=1')));
    assert.deepEqual(await fetchFooterLatestSets('one_piece', { now: clock.now }), HERO);
    assert.equal(askedFor(asked, 'hero=1').length, 2, 'the kept rows answer the read that came after');
  });
});

test('one game’s rows are not kept for another', async () => {
  await withApi({ '/api/marketplace-expansion-page': [200, { expansions: HERO }] }, async (asked) => {
    const clock = clocked();
    await fetchFooterLatestSets('one_piece', { now: clock.now });
    await fetchFooterLatestSets('one_piece', { now: clock.now });
    await fetchFooterLatestSets('pokemon', { now: clock.now });
    await fetchFooterLatestSets('', { now: clock.now });
    assert.deepEqual(
      askedFor(asked, 'hero=1').map((address) => new URL(address).searchParams.get('game')),
      ['one_piece', null],
    );
  });
});

test('a game rendered twice in a minute reads the sets once', async () => {
  await withApi(
    {
      '/api/marketplace-card-page': [200, POKEMON_CARD],
      '/api/marketplace-expansion-page': [200, { expansions: HERO }],
    },
    async (asked) => {
      for (let page = 0; page < 2; page += 1) {
        const response = await handleMarketplaceCardOgRequest(
          new Request('https://pokoin.com/marketplace/en/cards/123/charizard', { headers: CRAWLER }),
          {},
          {},
        );
        assert.ok((await response.text()).includes('<a href="/marketplace/sets/set-six">Set Six</a>'));
      }
      assert.equal(askedFor(asked, '/api/marketplace-expansion-page').length, 1);
    },
  );
});
