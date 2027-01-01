/**
 * The site footer as crawler HTML: the links `market/src/footer-links.js` gives
 * the app's `Footer`, written as plain nav blocks so a card or hub page built by
 * a worker hands over the same site-wide links a person sees. Pure — no DOM, no
 * network, no fetch: the newest sets of the game arrive as data from the caller,
 * and an empty list is an answer like any other.
 */
import { footerLinks } from '../market/src/footer-links.js';
import { publicGamePath } from '../market/src/game.js';

/** Columns a crawler page carries, in the order the app shows them. The account
 * column belongs to a signed-in person, and a worker page has no such person. */
const GROUP_ORDER = ['browse', 'sets', 'games', 'marketplace'];

/** Headings of the two rows the module holds as links, not as a named column. */
const SAFETY_TITLE = 'Buyer safety';
const LEGAL_TITLE = 'Legal';

/** Path segments a game owns, so only these take its slug (`GAME_SCOPED_SEGMENTS`
 * in `market/src/game.js`): account, legal and every other game-less path stays
 * where the app leaves it. */
const GAME_SEGMENTS = new Set(['marketplace', 'product', 'competitive']);

function escapeHtml(value) {
  return String(value || '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

/** A row of the game of the page, written the way the app writes it. */
function rowAddress(to, game) {
  const segment = String(to || '').split(/[/?#]/)[1] || '';
  return GAME_SEGMENTS.has(segment) ? publicGamePath(to, game) : to;
}

/**
 * One column: a labelled nav, its heading, and its rows. A row with no address
 * (an action the page cannot run) and a row that only keeps the column's height
 * (an empty set slot) stand in the app's data, not in this HTML.
 */
function navHtml(title, links, { game = '', prefixed = true } = {}) {
  const rows = (links || [])
    .filter((row) => !row.slot && row.to)
    .map((row) => `      <li><a href="${escapeHtml(prefixed ? rowAddress(row.to, game) : row.to)}">`
      + `${escapeHtml(row.label)}</a></li>`)
    .join('\n');
  const list = rows ? `\n${rows}\n    ` : '';
  return `\n  <nav aria-label="${escapeHtml(title)}">\n    <h2>${escapeHtml(title)}</h2>\n    <ul>${list}</ul>\n  </nav>`;
}

/**
 * The footer block of one crawler page. `game` is the game of the page, and
 * `latestSets` the rows of `/api/marketplace-expansion-page?hero=1&limit=6` for
 * it: without them the set column still shows its heading and its way out.
 */
export function footerBlockHtml({ lang = 'en', game = '', latestSets = [] } = {}) {
  const out = footerLinks({ lang, game, signedIn: false, signInTo: '', latestSets });
  const byId = new Map((out.groups || []).map((group) => [group.id, group]));
  const columns = GROUP_ORDER
    .map((id) => byId.get(id))
    .filter(Boolean)
    .map((group) => navHtml(group.title, group.links, { game, prefixed: group.id !== 'games' }));
  const rows = [
    ...columns,
    navHtml(SAFETY_TITLE, out.safety, { game }),
    navHtml(LEGAL_TITLE, out.legal, { game }),
  ];
  return `<footer>${rows.join('')}\n</footer>`;
}
