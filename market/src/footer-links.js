/**
 * Every address the site footer shows, in one module: no framework, no DOM, no
 * network, so a Cloudflare worker can import it and build the same block the
 * browser shows. `Footer` renders what comes back and writes no link of its own.
 *
 * The footer belongs to the game of the page: the titles carry its name, the set
 * rows are the newest ones of its own catalogue (the caller reads them; this
 * module never asks), only the hubs it has are offered, and only what it sells.
 *
 * An address stands once in the footer, except the two repeats that are the
 * point of a column: the sets index, which the newest sets lead out to and the
 * browse column reaches directly, and the marketplace home, which is both the
 * current game's row in the game column and the Marketplace column's first row.
 * A row allowed to repeat says so, and the test names both.
 */
import { catalogLinks } from './catalog-links.js';
import { GAMES, gameSwitcherGames, knownGameId } from './game.js';
import { APP } from './punchouts.js';
import { SOCIAL_PROFILES } from './social-links.js';

/** Rows of `catalogLinks` that hold cards of any game; the rest is Pokémon data. */
const SHARED_HUBS = new Set(['/marketplace/sets']);

/** The one sets index of the site; every game's set rows live under it. */
const SETS_INDEX = '/marketplace/sets';

/** Set rows the column shows, newest first, and the room it keeps for them. */
export const LATEST_SET_LIMIT = 6;

/** Social buttons, in the order the bottom row shows them. */
const SOCIAL_ICONS = { youtube: 'youtube', x: 'x' };

/** A set row of `/api/marketplace-expansion-page?hero=1` into a footer row. */
function setLink(row) {
  const slug = String(row?.slug || '').trim();
  const label = String(row?.name || row?.expansionName || '').trim();
  if (!slug || !label) return null;
  return { to: `${SETS_INDEX}/${slug}`, label };
}

function latestRows(rows) {
  return Array.isArray(rows) ? rows : [];
}

/**
 * The newest six sets, in the answer's order, plus an empty row for every place
 * one of them has not taken yet: the column keeps its height either way, so
 * nothing below it moves when the answer lands.
 */
function setRows(rows) {
  const taken = [];
  for (const row of latestRows(rows)) {
    if (taken.length >= LATEST_SET_LIMIT) break;
    const link = setLink(row);
    if (link) taken.push(link);
  }
  while (taken.length < LATEST_SET_LIMIT) taken.push({ slot: true });
  return taken;
}

/** True when the answer is ordered by date: a game whose sets carry no id is ordered by size. */
function hasLatest(rows) {
  return latestRows(rows).some((row) => Number(row?.expansionId ?? row?.expansion_id) > 0);
}

/** A game's marketplace home, un-prefixed: Pokémon lives at the apex path. */
function gameHome(row) {
  return row.slug ? `/${row.slug}/marketplace` : '/marketplace';
}

export function footerLinks(options = {}) {
  const {
    lang = 'en',
    game = 'pokemon',
    signedIn = false,
    signInTo = '',
    latestSets = [],
  } = options;
  const id = knownGameId(game) || 'pokemon';
  const current = GAMES[id];
  const pokemon = id === 'pokemon';

  const claimed = new Set();
  const once = (rows) => rows.filter((row) => {
    if (!row.to) return true;
    if (claimed.has(row.to) && !row.repeat) return false;
    claimed.add(row.to);
    return true;
  });

  const browse = {
    id: 'browse',
    title: `Browse ${current.name} cards`,
    links: once([
      ...catalogLinks(lang).filter((row) => pokemon || SHARED_HUBS.has(row.to)),
      // Pokoin News is its own site; a plain anchor keeps the full page load.
      // Its hubs exist for Pokémon and for the games that have stories, and this
      // build has no word on which those are, so only Pokémon is offered.
      ...(pokemon ? [{ to: '/news', label: 'News', reload: true }] : []),
    ]),
  };

  const sets = {
    id: 'sets',
    title: hasLatest(latestSets) ? `Latest ${current.name} sets` : `${current.name} sets`,
    links: once([
      ...setRows(latestSets),
      { to: SETS_INDEX, label: `All ${current.name} sets`, icon: 'arrow', repeat: 'sets-index' },
    ]),
  };

  const games = {
    id: 'games',
    title: 'Trading card games',
    links: once(gameSwitcherGames().map((row) => ({
      to: gameHome(row),
      label: row.name,
      current: row.id === id,
      repeat: row.id === id ? 'game-home' : '',
    }))),
  };

  const marketplace = [
    // The game of the page, at the same home its row in the game column points to.
    { to: gameHome(current), label: 'Marketplace', repeat: 'game-home' },
    { to: APP.buysell, label: 'CardGTS' },
  ];
  if (current.features?.competitive) marketplace.push({ to: APP.competitive, label: 'Competitive' });
  marketplace.push(
    { to: '/invite', label: 'Invite & Ambassadors' },
    { to: APP.about, label: 'About' },
  );

  const account = [
    { to: APP.inventory, label: 'MyPokoin' },
    { to: APP.orders, label: 'Orders' },
    { to: APP.wallet, label: 'Wallet' },
  ];
  if (!signedIn && signInTo) account.push({ to: signInTo, label: 'Sign in' });

  return {
    groups: [browse, sets, games, { id: 'marketplace', title: 'Marketplace', links: once(marketplace) }, { id: 'account', title: 'Account', links: once(account) }],
    safety: once([
      { to: APP.protection, label: 'Buyer protection', icon: 'shield' },
      { to: '/mypokoin/safe', label: 'Trade Safe', icon: 'lock' },
      { to: '/flex', label: 'Pokoin Flex', icon: 'sparkle' },
    ]),
    legal: once([
      { to: APP.privacy, label: 'Privacy' },
      // A choice already made has to be changeable from the page itself.
      { action: 'cookie-settings', label: 'Cookie settings' },
      { to: '/sitemap', label: 'Site map' },
      { to: APP.contact, label: 'Contact' },
    ]),
    social: Object.keys(SOCIAL_ICONS).map((key) => {
      const row = SOCIAL_PROFILES.find((profile) => profile.id === key);
      return { to: row.to, label: `Pokoin on ${row.name}`, icon: SOCIAL_ICONS[key] };
    }),
  };
}
