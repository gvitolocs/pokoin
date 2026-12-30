import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';

const jsx = readFileSync(new URL('./Expansion.jsx', import.meta.url), 'utf8');
const cover = readFileSync(new URL('../components/SetCoverTile.jsx', import.meta.url), 'utf8');
const badge = readFileSync(new URL('../components/SetOwnershipBadge.jsx', import.meta.url), 'utf8');
const css = readFileSync(new URL('../../../market/src/desk.css', import.meta.url), 'utf8');
const styles = readFileSync(new URL('../../../market/src/styles.css', import.meta.url), 'utf8');
const artist = readFileSync(new URL('./Artist.jsx', import.meta.url), 'utf8');
const hub = readFileSync(new URL('./PokemonHub.jsx', import.meta.url), 'utf8');

/** The text inside every `@media (condition) { … }` block of desk.css. */
function mediaBodies(condition) {
  const needle = `@media ${condition}`;
  const out = [];
  let from = 0;
  for (;;) {
    const at = css.indexOf(needle, from);
    if (at < 0) return out.join('\n');
    const open = css.indexOf('{', at);
    let depth = 0;
    let i = open;
    for (; i < css.length; i += 1) {
      if (css[i] === '{') depth += 1;
      else if (css[i] === '}' && (depth -= 1) === 0) break;
    }
    out.push(css.slice(open + 1, i));
    from = i + 1;
  }
}

function ruleBody(selector, condition) {
  const where = condition ? mediaBodies(condition) : css;
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const match = where.match(new RegExp(`(^|\\n)\\s*${escaped}\\s*\\{([^}]*)\\}`));
  assert.ok(match, `no rule for ${selector} in ${condition || 'desk.css'}`);
  return match[2];
}

test('the set desk view buttons are the form’s own child, after the filters', () => {
  assert.match(jsx, /\n {8}<div class="set-view" role="group" aria-label="View">/);
  const bar = jsx.slice(jsx.indexOf('<div class="set-browse-bar">'), jsx.indexOf('<div class="set-filters">'));
  assert.doesNotMatch(bar, /set-view/);
  const view = jsx.indexOf('<div class="set-view"');
  assert.ok(
    view > jsx.indexOf('<div class="set-filters">') && view < jsx.indexOf('<p class="result-count">'),
    'the view buttons must sit between the filters and the count',
  );
});

test('the desktop set desk pins the view buttons right and lets the filters wrap', () => {
  assert.match(ruleBody('.set-desk .set-view', '(min-width: 721px)'), /margin-left:\s*auto/);
  const filters = ruleBody('.set-desk .set-filters', '(min-width: 721px)');
  assert.match(filters, /flex:\s*0 1 auto/);
  assert.match(filters, /flex-wrap:\s*wrap/);
  assert.doesNotMatch(css, /\.set-desk \.set-filters\s*\{[^}]*flex-wrap:\s*nowrap/);
});

test('the phone set desk puts the view buttons beside the sort on the form grid', () => {
  const browse = ruleBody('.set-desk .set-browse', '(max-width: 720px)');
  assert.match(browse, /grid-template-columns:\s*minmax\(0,\s*1fr\) auto/);
  assert.match(browse, /"search search"\s*"sort view"\s*"filters filters"\s*"count count"/);
  assert.match(ruleBody('.set-desk .set-browse-bar', '(max-width: 720px)'), /display:\s*contents/);
  assert.match(ruleBody('.set-desk .set-view', '(max-width: 720px)'), /grid-area:\s*view/);
  assert.match(ruleBody('.set-desk .set-view', '(max-width: 720px)'), /justify-self:\s*end/);
  assert.match(ruleBody('.set-desk .set-filters', '(max-width: 720px)'), /grid-area:\s*filters/);
  assert.match(ruleBody('.set-desk .set-browse > .result-count', '(max-width: 720px)'), /grid-area:\s*count/);
});

test('the artist and species desks keep the shared browse bar grid', () => {
  assert.match(ruleBody('.set-browse-bar', '(max-width: 720px)'), /display:\s*grid/);
  assert.doesNotMatch(artist, /\bset-desk\b/);
  assert.doesNotMatch(hub, /\bset-desk\b/);
});

test('the set desk header renders the title icon without a background box and keeps SEO description', () => {
  assert.doesNotMatch(jsx, /<PageHead\b/);
  assert.match(jsx, /<SeoHead[^>]*description=\{ledeText\(\)\}/);
  const markMatch = styles.match(/\.set-cover-mark,\s*\n\.set-cover-stage-mark\s*\{([^}]*)\}/);
  assert.ok(markMatch, 'no rule for .set-cover-mark in styles.css');
  assert.match(markMatch[1], /background:\s*transparent/);
  assert.match(markMatch[1], /border:\s*0/);
  assert.doesNotMatch(markMatch[1], /var\(--g2\)/);
});

test('the set desk puts SetCoverTile (Tile 0) with animated SetOwnershipBadge before the first card', () => {
  assert.match(jsx, /<CardSelectGrid[\s\S]*<SetCoverTile[\s\S]*<For each=\{shown\(\)\}/);
  assert.match(jsx, /computeSetOwnership\(deskList\(\),\s*ownedCardIndex\(\)\)/);
  assert.match(jsx, /<Show when=\{!loading\(\) && filtersOn\(\)\}>\s*<p class="result-count">/);
  assert.doesNotMatch(jsx, /of \$\{deskTotal\(\)\.toLocaleString\(\)\}/);
  assert.match(cover, /<h1 class="set-cover-title">/);
  assert.match(cover, /<SetOwnershipBadge[\s\S]*variant="tile"/);
  assert.doesNotMatch(cover, /\bclassList=/);
  const tileMatch = styles.match(/\.set-cover-tile\s*\{([^}]*)\}/);
  assert.ok(tileMatch, 'no rule for .set-cover-tile in styles.css');
  assert.match(tileMatch[1], /aspect-ratio:\s*63\s*\/\s*88/);
  assert.match(badge, /untrack\(source\)/);
  assert.match(badge, /untrack\(shown\)/);
  assert.match(badge, /createEffect\(source,\s*\(rawTarget\)/);
  assert.doesNotMatch(badge, /\bclassList=/);
  assert.match(badge, /role="progressbar"/);
  assert.match(badge, /owned of \$\{total\(\)\.toLocaleString\(\)\}/);
  assert.match(styles, /@media \(prefers-reduced-motion: reduce\)/);
});

test('the set desk takes its rows through setDeskRows, oversized printings included only as a rescue', () => {
  assert.match(jsx, /const deskCards = createMemo\(\(\) => setDeskRows\(cards\(\)\)\);/);
  assert.match(jsx, /import \{[^}]*setDeskRows[^}]*\} from '@market\/search-filters\.js';/);
  // The page no longer filters the payload itself, so nothing can hand an oversized
  // card back to the grid, the "matching" count, the ownership gauge or the sort.
  assert.doesNotMatch(jsx, /isSetDeskCard/);
  assert.match(jsx, /filterExpansionCards\(deskCards\(\)/);
  assert.match(jsx, /uniqueSearchOptions\(deskCards\(\)/);
});

test('the set desk removes the visual breadcrumb trail while preserving SeoHead', () => {
  assert.doesNotMatch(jsx, /<SeoCrumbs\b/);
  assert.doesNotMatch(jsx, /SeoCrumbs/);
  assert.match(jsx, /<SeoHead[^>]*canonical=/);
});

test('SetCoverTile drives 3D holographic tilt and foil glow purely via CSS custom properties', () => {
  assert.match(cover, /setProperty\('--rx'/);
  assert.match(cover, /setProperty\('--ry'/);
  assert.match(cover, /setProperty\('--holo-angle'/);
  assert.match(cover, /class="set-cover-aura"/);
  assert.match(cover, /class="set-cover-sheen"/);
  assert.match(styles, /@property --cover-angle/);
  assert.match(styles, /@keyframes set-cover-orbit/);
  assert.match(styles, /@keyframes set-cover-breathe/);
  assert.match(styles, /@keyframes set-cover-sweep/);
});

test('card tile hover zoom is GPU-composited without filter transitions or nested backdrop-filter', () => {
  const tileArt = styles.match(/\n\.tile-art\s*\{([^}]*transform-origin:[^}]*)\}/);
  assert.ok(tileArt, 'no .tile-art rule in styles.css');
  assert.doesNotMatch(tileArt[1], /transition:[^;]*\bfilter\b/);
  assert.match(tileArt[1], /cubic-bezier/);
  const tileRule = styles.match(/(^|\n)\.tile\s*\{([^}]*)\}/);
  assert.ok(tileRule, 'no .tile rule in styles.css');
  assert.match(tileRule[2], /transition:\s*z-index/);
  const quoteArt = styles.match(/(^|\n)\.tile-quote > \.tile-art\s*\{([^}]*)\}/);
  assert.ok(quoteArt, 'no .tile-quote > .tile-art rule in styles.css');
  assert.match(quoteArt[2], /overflow:\s*visible/);
  assert.doesNotMatch(styles, /\.tile-quote \.quote-bid,[\s\S]{0,160}backdrop-filter:/);
});
