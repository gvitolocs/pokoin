import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import {
  artworkFigureCutoutSrc,
  artworkFigureMaskSrc,
  cardCtId,
  figureCutoutDenied,
} from './art-figure-mask.js';
import { FIGURE_CUTOUT_DENIED_CARDS, FIGURE_CUTOUT_DENIED_COUNT } from './figure-cutouts-denied.js';
import {
  DENIED_FILE,
  parseDeniedCardList,
  renderDeniedSource,
  renderManifestSource,
} from '../../scripts/generate-figure-cutouts-manifest.mjs';

const FIXTURES = '../../docs/handoff/compact-c1/fixtures/';

/** Rows exactly as the site receives them: an expansion page, the artist album, the raw
 * per-card versions query. */
function fixtureRows(file) {
  const body = JSON.parse(readFileSync(new URL(`${FIXTURES}${file}`, import.meta.url), 'utf8'));
  const rows = Array.isArray(body) ? body : body.cards;
  assert.ok(Array.isArray(rows) && rows.length > 0, `${file} should carry card rows`);
  return rows;
}

/** Make the shipped set name exactly `ids` for the duration of `body`, whatever it holds. */
function withDenied(ids, body) {
  const added = ids.filter((id) => !FIGURE_CUTOUT_DENIED_CARDS.has(id));
  const removed = ids.filter((id) => FIGURE_CUTOUT_DENIED_CARDS.has(id));
  for (const id of added) FIGURE_CUTOUT_DENIED_CARDS.add(id);
  for (const id of removed) FIGURE_CUTOUT_DENIED_CARDS.delete(id);
  try {
    body();
  } finally {
    for (const id of added) FIGURE_CUTOUT_DENIED_CARDS.delete(id);
    for (const id of removed) FIGURE_CUTOUT_DENIED_CARDS.add(id);
  }
}

test('a card row names its own catalogue id whichever of the three shapes it arrived in', () => {
  const rivals = fixtureRows('expansion-destined-rivals.json');
  const versions = fixtureRows('card-versions-card.json');
  const album = fixtureRows('artist-arita.json');

  // The tile row carries only the public id, which is twice the catalogue id; the raw rows
  // carry the catalogue id itself.
  const tile = rivals.find((row) => row.name === 'Levincia');
  const raw = versions.find((row) => row.name === 'Levincia');
  const drawn = album.find((row) => row.name === 'Bulbasaur' && row.expansion_name === 'Base Set');
  assert.equal(tile.id, tile.card_id);
  assert.equal(cardCtId(tile), '334063');
  assert.equal(cardCtId(raw), raw.blueprint_id);
  assert.equal(cardCtId(raw), '334063');
  assert.equal(cardCtId(drawn), drawn.blueprint_id);
  assert.equal(cardCtId({ ...drawn, ct_id: '111191' }), '111191');
  assert.equal(cardCtId({}), '');
  assert.equal(cardCtId({ card_id: 'not-a-card' }), '');

  // No fixture card id is odd, so the doubling can be checked on every row of every shape.
  for (const rows of [rivals, versions, album, fixtureRows('search-charizard.json')]) {
    for (const row of rows) {
      assert.equal(
        String(Number(cardCtId(row)) * 2),
        String(row.card_id),
        `${row.name} (${row.card_id}) should read as twice its catalogue id`,
      );
    }
  }
});

test('the deny list refuses every printing it names, including the one drawn on', () => {
  const rows = fixtureRows('search-charizard.json').filter((row) => row.version === 'v224034');
  assert.equal(rows.length, 3, 'three printings of one version should be in the rows');
  const [drawnOn, refused, alsoRefused] = rows;
  const ids = rows.map((row) => Number(cardCtId(row)));
  const denied = new Set(ids);

  assert.equal(figureCutoutDenied(drawnOn, denied), true);
  assert.equal(figureCutoutDenied(refused, denied), true);
  assert.equal(figureCutoutDenied(alsoRefused, denied), true);
  // A printing the list does not name keeps its picture, and a row that names no card is
  // refused nothing.
  assert.equal(figureCutoutDenied(drawnOn, new Set(ids.slice(1))), false);
  assert.equal(figureCutoutDenied(drawnOn, new Set()), false);
  assert.equal(figureCutoutDenied({ name: 'an unlisted card' }, denied), false);
});

test('a denied printing is drawn its silhouette, and so is the printing it was generated from', () => {
  const rows = fixtureRows('search-charizard.json').filter((row) => row.version === 'v224034');
  const [drawnOn, refused, alsoRefused] = rows;
  const ids = rows.map((row) => Number(cardCtId(row)));
  withDenied(ids, () => {
    // The row the picture was generated from is no protection: what matters is whose figure the
    // cut-out shows, and that is measured per card.
    assert.equal(artworkFigureCutoutSrc(drawnOn), '');
    assert.equal(artworkFigureCutoutSrc(refused), '');
    assert.equal(artworkFigureCutoutSrc(alsoRefused), '');
    // The picture they are drawn instead is the version's silhouette, on the same cache-bust.
    assert.match(
      artworkFigureMaskSrc(refused),
      /^\/card-images\/figure-masks-clean\/v224034\.webp\?v=heal-\d+$/,
    );
  });
  withDenied(ids.slice(1), () => {
    assert.match(
      artworkFigureCutoutSrc(drawnOn),
      /^\/card-images\/figure-cutouts\/v224034\.webp\?v=heal-\d+$/,
    );
    assert.equal(artworkFigureCutoutSrc(refused), '');
  });
  // A special foil is refused its cut-out by the rarity veto, listed or not.
  assert.equal(artworkFigureCutoutSrc({ ...refused, rarity: 'Gold Secret Rare' }), '');
});

test('the denied-card list skips comments, blank lines and per-line notes, and names a bad line', () => {
  const text = [
    '# what the file is',
    '',
    '   ',
    '334063\t# Levincia',
    '111191 # Bulbasaur',
    '121421',
    '334063\t# listed twice',
    '#\tcommented out',
  ].join('\n');
  assert.deepEqual(parseDeniedCardList(text), ['334063', '111191', '121421']);
  assert.deepEqual(parseDeniedCardList(''), []);
  assert.deepEqual(parseDeniedCardList('# only comments\n\n'), []);

  const badLines = [
    ['# header', 'v334063\t# a version, not a card'],
    ['# header', '', '111191a\t# not digits'],
    ['', '# header', '   ', '334063 bare words'],
  ];
  for (const lines of badLines) {
    const expected = lines.length;
    assert.throws(
      () => parseDeniedCardList(`${lines.join('\n')}\n`),
      (err) => err.message.includes(`line ${expected}`),
      `${JSON.stringify(lines[lines.length - 1])} should be rejected naming line ${expected}`,
    );
  }
});

test('the deny list survives the generator round trip', async () => {
  const root = mkdtempSync(join(tmpdir(), 'figure-cutout-lists-'));
  try {
    const versions = ['v224034', 'v242842', 'v651326'];
    const dir = join(root, 'with-entries');
    const empty = join(root, 'empty');
    mkdirSync(dir, { recursive: true });
    mkdirSync(empty, { recursive: true });
    writeFileSync(join(dir, 'figure-cutouts-manifest.js'), renderManifestSource('heal-1', versions), 'utf8');
    writeFileSync(
      join(dir, 'figure-cutouts-denied.js'),
      renderDeniedSource(['334063', '284040', '334063', 'not-an-id']),
      'utf8',
    );
    writeFileSync(join(empty, 'figure-cutouts-manifest.js'), renderManifestSource('heal-1', versions), 'utf8');
    writeFileSync(join(empty, 'figure-cutouts-denied.js'), renderDeniedSource([]), 'utf8');

    const shipped = await import(pathToFileURL(join(dir, 'figure-cutouts-manifest.js')).href);
    const shippedDenied = await import(pathToFileURL(join(dir, 'figure-cutouts-denied.js')).href);
    assert.deepEqual(
      shipped.decodeFigureCutoutVersions(shipped.FIGURE_CUTOUT_V_DELTAS_B36, shipped.FIGURE_CUTOUT_EXTRA),
      new Set(versions),
    );
    assert.deepEqual([...shippedDenied.FIGURE_CUTOUT_DENIED_CARDS].sort((a, b) => a - b), [284040, 334063]);
    assert.equal(shippedDenied.FIGURE_CUTOUT_DENIED_COUNT, 2);
    assert.equal(shippedDenied.FIGURE_CUTOUT_DENIED_CARDS.size, shippedDenied.FIGURE_CUTOUT_DENIED_COUNT);
    assert.equal(
      figureCutoutDenied({ card_id: '668126' }, shippedDenied.FIGURE_CUTOUT_DENIED_CARDS),
      true,
    );
    assert.equal(
      figureCutoutDenied({ card_id: '568080' }, shippedDenied.FIGURE_CUTOUT_DENIED_CARDS),
      true,
    );
    assert.equal(
      figureCutoutDenied({ card_id: '224034' }, shippedDenied.FIGURE_CUTOUT_DENIED_CARDS),
      false,
    );

    // The manifest carries versions and nothing else: no printing is exempt from the list.
    assert.equal('FIGURE_CUTOUT_OWNERS' in shipped, false);
    assert.equal('decodeFigureCutoutOwners' in shipped, false);

    // An empty list is a list: it decodes to nothing and the veto then refuses nobody.
    const bareDenied = await import(pathToFileURL(join(empty, 'figure-cutouts-denied.js')).href);
    assert.deepEqual([...bareDenied.FIGURE_CUTOUT_DENIED_CARDS], []);
    assert.equal(bareDenied.FIGURE_CUTOUT_DENIED_COUNT, 0);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('every card in the deny list is in the set the site reads', () => {
  const listed = parseDeniedCardList(readFileSync(DENIED_FILE, 'utf8'));
  assert.equal(
    FIGURE_CUTOUT_DENIED_COUNT,
    FIGURE_CUTOUT_DENIED_CARDS.size,
    'the denied count should be the size of the set',
  );
  for (const id of listed) {
    assert.equal(
      FIGURE_CUTOUT_DENIED_CARDS.has(Number(id)),
      true,
      `${id} is denied by the list but not by the shipped module`,
    );
  }
});
