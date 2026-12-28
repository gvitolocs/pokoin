import test from 'node:test';
import assert from 'node:assert/strict';
import { fetchLatestSets } from './api.js';
import { catalogLinks } from './catalog-links.js';
import { footerLinks } from './footer-links.js';
import { GAMES, gameSwitcherGames } from './game.js';
import { localStorable } from './local-read.js';

const SIGN_IN = '/auth?from=/marketplace';

/** An answer of `/api/marketplace-expansion-page?hero=1&limit=6`, newest first. */
const HERO = [
  { name: 'Set Six', slug: 'set-six', expansionId: 61, cardCount: 64 },
  { name: 'Set Five', slug: 'set-five', expansionId: 60, cardCount: 90 },
  { name: 'Set Four', slug: 'set-four', expansionId: 59, cardCount: 72 },
  { name: 'Set Three', slug: 'set-three', expansionId: 58, cardCount: 81 },
  { name: 'Set Two', slug: 'set-two', expansionId: 57, cardCount: 66 },
  { name: 'Set One', slug: 'set-one', expansionId: 56, cardCount: 120 },
];

function built(options) {
  return footerLinks({
    lang: 'en',
    game: 'pokemon',
    signedIn: false,
    signInTo: SIGN_IN,
    latestSets: HERO,
    ...options,
  });
}

function group(out, id) {
  return out.groups.find((row) => row.id === id);
}

/** Everything the footer can point at: the groups, the pills, the bottom row. */
function addresses(out) {
  return [...out.groups.flatMap((row) => row.links), ...out.safety, ...out.legal, ...out.social];
}

const pokemonOut = built();
const opOut = built({ game: 'one_piece' });
const signedIn = built({ signedIn: true });

test('the columns stand in one order and carry the name of the game', () => {
  assert.deepEqual(pokemonOut.groups.map((row) => row.id), ['browse', 'sets', 'games', 'marketplace', 'account']);
  assert.deepEqual(opOut.groups.map((row) => row.id), pokemonOut.groups.map((row) => row.id));
  assert.deepEqual(signedIn.groups.map((row) => row.id), pokemonOut.groups.map((row) => row.id));
  assert.deepEqual(
    pokemonOut.groups.map((row) => row.title),
    ['Browse Pokémon cards', 'Latest Pokémon sets', 'Trading card games', 'Marketplace', 'Account'],
  );
  assert.deepEqual(
    opOut.groups.slice(0, 2).map((row) => row.title),
    ['Browse One Piece cards', 'Latest One Piece sets'],
  );
});

/** A game whose sets carry no id is ordered by size, so "latest" would be untrue. */
test('the set column is only called latest when the answer is ordered by date', () => {
  assert.equal(group(built({ game: 'one_piece', latestSets: [{ name: 'Alpha', slug: 'alpha', cardCount: 40 }] }), 'sets').title, 'One Piece sets');
  assert.equal(group(built({ game: 'one_piece', latestSets: [] }), 'sets').title, 'One Piece sets');
  assert.equal(group(built({ game: 'one_piece', latestSets: [{ name: 'Alpha', slug: 'alpha', expansion_id: 7 }] }), 'sets').title, 'Latest One Piece sets');
  assert.equal(group(built({ game: 'magic', latestSets: [{ name: 'Alpha', slug: 'alpha', expansionId: 7 }] }), 'sets').title, 'Latest Magic sets');
});

test('the set rows follow the answer, at most six, in its order', () => {
  const links = group(built({ latestSets: [...HERO, { name: 'Older', slug: 'older', expansionId: 55 }] }), 'sets').links;
  assert.deepEqual(
    links.filter((row) => !row.slot).map((row) => row.to),
    [...HERO.map((row) => `/marketplace/sets/${row.slug}`), '/marketplace/sets'],
  );
  assert.deepEqual(links.filter((row) => !row.slot).map((row) => row.label).slice(0, 6), HERO.map((row) => row.name));
});

test('the set column keeps its room and its way out even with nothing to show', () => {
  for (const rows of [HERO, [], [{ name: 'Alpha', slug: 'alpha', expansionId: 3 }]]) {
    const links = group(built({ latestSets: rows }), 'sets').links;
    assert.equal(links.length, 7, `six rows of room and one way out, got ${links.length}`);
    assert.equal(links.filter((row) => row.slot).length, 6 - Math.min(rows.length, 6));
    const out = links.at(-1);
    assert.deepEqual(
      { to: out.to, label: out.label, icon: out.icon },
      { to: '/marketplace/sets', label: 'All Pokémon sets', icon: 'arrow' },
    );
  }
  assert.equal(group(built({ game: 'riftbound', latestSets: [] }), 'sets').links.at(-1).label, 'All Riftbound sets');
});

test('Sign in is offered only to a visitor who is signed out', () => {
  const label = (out) => group(out, 'account').links.filter((row) => row.label === 'Sign in');
  assert.deepEqual(label(pokemonOut).map((row) => row.to), [SIGN_IN]);
  assert.deepEqual(label(signedIn), []);
  assert.deepEqual(label(built({ signedIn: false, signInTo: '' })), []);
});

test('an address stands once, except the two repeats a column exists for', () => {
  const cases = [
    // The newest sets lead out to the sets index the browse column reaches, and
    // the game of the page is both its own game row and the Marketplace row.
    [pokemonOut, ['/marketplace', '/marketplace/sets']],
    [signedIn, ['/marketplace', '/marketplace/sets']],
    [built({ lang: 'de' }), ['/marketplace', '/marketplace/sets']],
    [opOut, ['/marketplace/sets', '/one-piece/marketplace']],
    [built({ game: 'magic', signedIn: true }), ['/magic/marketplace', '/marketplace/sets']],
  ];
  for (const [out, repeats] of cases) {
    for (const links of [...out.groups.map((section) => section.links), out.safety, out.legal].map((rows) => rows.map((row) => row.to).filter(Boolean))) {
      assert.deepEqual(links.filter((to, at) => links.indexOf(to) !== at), [], 'one column lists an address twice');
    }
    const counts = new Map();
    for (const row of addresses(out)) {
      if (row.to) counts.set(row.to, (counts.get(row.to) || 0) + 1);
    }
    assert.deepEqual([...counts].filter(([, times]) => times > 1).map(([to]) => to).sort(), repeats);
    const claimed = new Set();
    for (const row of addresses(out)) {
      if (!row.to) continue;
      // A row that takes an address another column holds has to say why.
      if (claimed.has(row.to)) assert.ok(row.repeat, `${row.to} shows twice without saying why`);
      claimed.add(row.to);
    }
  }
});

test('the two repeats are the sets index and the game the page is in', () => {
  assert.deepEqual(addresses(pokemonOut).filter((row) => row.repeat).map((row) => [row.to, row.repeat]), [
    ['/marketplace/sets', 'sets-index'],
    ['/marketplace', 'game-home'],
    ['/marketplace', 'game-home'],
  ]);
  assert.deepEqual(addresses(opOut).filter((row) => row.repeat).map((row) => [row.to, row.repeat]), [
    ['/marketplace/sets', 'sets-index'],
    ['/one-piece/marketplace', 'game-home'],
    ['/one-piece/marketplace', 'game-home'],
  ]);
});

/** A duplicated row in the answer is shown once: only data-driven rows can collide. */
test('the set rows refuse an address a column already has', () => {
  const links = group(built({
    latestSets: [
      { name: 'Alpha', slug: 'alpha', expansionId: 9 },
      { name: 'Alpha again', slug: 'alpha', expansionId: 8 },
    ],
  }), 'sets').links.slice(0, -1);
  assert.deepEqual(links.filter((row) => !row.slot).map((row) => row.label), ['Alpha']);
});

test('every address is a site path or a full https link', () => {
  for (const row of [...addresses(pokemonOut), ...addresses(built({ game: 'magic' }))]) {
    if (row.slot) continue;
    assert.ok(row.to || row.action, `neither an address nor an action: ${JSON.stringify(row)}`);
    if (!row.to) continue;
    assert.ok(
      (row.to.startsWith('/') && !row.to.startsWith('//')) || row.to.startsWith('https://'),
      `poorly formed address: ${row.to}`,
    );
  }
});

test('the game column is the header switcher: its games, its order, not the whole table', () => {
  const rows = gameSwitcherGames();
  assert.ok(rows.length < Object.keys(GAMES).length, 'the switcher shows fewer games than the table holds');
  const cases = [[pokemonOut, 'Pokémon'], [opOut, 'One Piece']];
  for (const [out, name] of cases) {
    const links = group(out, 'games').links;
    assert.deepEqual(links.map((row) => row.label), rows.map((row) => row.name));
    assert.deepEqual(links.map((row) => row.to), rows.map((row) => (row.slug ? `/${row.slug}/marketplace` : '/marketplace')));
    assert.deepEqual(links.filter((row) => row.current).map((row) => row.label), [name]);
  }
  // A game the switcher keeps behind its expand control marks no row.
  assert.deepEqual(group(built({ game: 'union_arena' }), 'games').links.filter((row) => row.current), []);
});

test('Browse cards opens with exactly the rows of catalogLinks, for Pokémon', () => {
  for (const lang of ['en', 'it', 'ja']) {
    const rows = catalogLinks(lang);
    const browse = group(built({ lang }), 'browse').links;
    assert.deepEqual(browse.slice(0, rows.length), rows);
    assert.deepEqual(browse.at(-1), { to: '/news', label: 'News', reload: true });
  }
});

/** The news site builds a hub per game with stories; the app has no word on which. */
test('a game other than Pokémon is shown only the hubs it has', () => {
  for (const id of ['one_piece', 'riftbound', 'magic']) {
    const out = built({ game: id });
    assert.deepEqual(group(out, 'browse').links.map((row) => row.to), ['/marketplace/sets']);
    const pokemonOnly = addresses(out).filter((row) => /\/(eras|artists|species|rarities|languages|guides|pokemon)(\/|$)/.test(row.to || ''));
    assert.deepEqual(pokemonOnly, [], JSON.stringify(pokemonOnly.map((row) => row.to)));
  }
});

test('Competitive is offered only to a game that has it', () => {
  for (const id of Object.keys(GAMES)) {
    const offers = group(built({ game: id }), 'marketplace').links.some((row) => row.to === '/marketplace/competitive');
    assert.equal(offers, Boolean(GAMES[id].features?.competitive), `${id} disagrees with game.js`);
  }
});

test('the bottom row carries the legal block and the two profiles', () => {
  assert.deepEqual(pokemonOut.legal.map((row) => row.to || row.action), [
    '/privacy',
    'cookie-settings',
    '/sitemap',
    '/contact',
  ]);
  assert.deepEqual(pokemonOut.social.map((row) => row.to), [
    'https://www.youtube.com/@pokoinpos',
    'https://x.com/PokoinPoS',
  ]);
  assert.deepEqual(pokemonOut.social.map((row) => row.label), ['Pokoin on YouTube', 'Pokoin on X']);
});

test('the safety pills are protection, the binder and Flex', () => {
  assert.deepEqual(pokemonOut.safety.map((row) => [row.to, row.label, row.icon]), [
    ['/protection', 'Buyer protection', 'shield'],
    ['/mypokoin/safe', 'Trade Safe', 'lock'],
    ['/flex', 'Pokoin Flex', 'sparkle'],
  ]);
});

/** The set column reads the catalogue through the store, never a bare fetch. */
test('the newest sets come from a stored catalogue read', async (t) => {
  const asked = [];
  const real = globalThis.fetch;
  globalThis.fetch = async (url) => {
    asked.push(String(url));
    return {
      ok: true,
      status: 200,
      text: async () => JSON.stringify({ expansions: [], game: 'one_piece' }),
      headers: { get: () => '' },
    };
  };
  t.after(() => { globalThis.fetch = real; });
  await fetchLatestSets({ game: 'one_piece', onUpdate: () => {} });
  assert.equal(asked.length, 1, JSON.stringify(asked));
  const url = new URL(asked[0]);
  assert.equal(url.pathname, '/api/marketplace-expansion-page');
  assert.equal(url.searchParams.get('hero'), '1');
  assert.equal(url.searchParams.get('limit'), '6');
  assert.equal(url.searchParams.get('game'), 'one_piece');
  assert.ok(localStorable(asked[0]), 'the address is one the local store keeps');
});
