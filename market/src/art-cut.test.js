import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  ART_CUT_BLEED_THUMB,
  ART_CUT_CARD_RATIO,
  ART_RECT_PAINTING,
  ART_TILE_ASPECT_TALL,
  ART_TILE_ASPECT_WIDE,
  artCutFor,
  artCutVars,
  artFamiliesFor,
  artRectAspect,
  artRectFor,
  artTileImageStyles,
  artTileStyles,
  drawnFamily,
  isFeatureAlbumArt,
  isItemAlbumCard,
  isLandscapePrintName,
  parseArtRect,
  visibleArtRect,
} from './art-cut.js';
import {
  ART_ERA_WINDOW_FAMILIES,
  ART_FULL_ART_FAMILIES,
  ART_TALL_RECT_ASPECT,
  ART_WINDOW_FAMILIES,
} from './data/art-frame-families.js';
import { TCG_ERA_CATALOG, TCG_ERA_ORDER } from './tcg-eras.js';

const RECT_KEYS = ['left', 'top', 'width', 'height'];

/** `{left, top, width, height} + cardRatio`, which is what every helper returns. */
function rect(left, top, width, height) {
  return { left, top, width, height, cardRatio: ART_CUT_CARD_RATIO };
}

function assertRectNear(actual, expected, label, tolerance = 1e-6) {
  for (const key of RECT_KEYS) {
    assert.ok(
      Math.abs(actual[key] - expected[key]) <= tolerance,
      `${label}: ${key} is ${actual[key]}, expected ${expected[key]}`,
    );
  }
}

function assertNear(actual, expected, label, tolerance = 0.02) {
  assert.ok(Math.abs(actual - expected) <= tolerance, `${label}: ${actual} vs ${expected}`);
}

/** A framed-window card of one era, spelled the way a catalog row spells it. */
function windowCard(fields) {
  return { name: 'Pikachu', number: '025/064', ...fields };
}

/**
 * What the album grid hands a tile. The one-row track is the column's own 88∶63, and
 * a two-row tile spans two tracks plus the row gap, so its box is a little narrower
 * than the cell the helper names. `gap` is `.grid.album-grid`'s `1rem`.
 */
function gridBox(columnWidth, rows = 1, gap = 16) {
  const track = (columnWidth * 63) / 88;
  return { width: columnWidth, height: rows * track + (rows - 1) * gap };
}

/**
 * The placement `market/src/art-cut.css` computes for the two-row cell, in CSS
 * percentages turned back into pixels: the rectangle fitted into the box whole and
 * centred in it. The three `min()` expressions in that rule are this one number.
 * `image*` is the card as a whole; the rest is the region the cell shows.
 */
function boxPlacement(rectangle, box) {
  const imageWidth = Math.min(
    box.width / rectangle.width,
    (box.height * ART_CUT_CARD_RATIO) / rectangle.height,
  );
  const imageHeight = imageWidth / ART_CUT_CARD_RATIO;
  const imageLeft = box.width / 2 - (rectangle.left + rectangle.width / 2) * imageWidth;
  const imageTop = box.height / 2 - (rectangle.top + rectangle.height / 2) * imageHeight;
  return {
    imageWidth,
    imageHeight,
    imageLeft,
    imageTop,
    left: imageLeft + rectangle.left * imageWidth,
    top: imageTop + rectangle.top * imageHeight,
    width: rectangle.width * imageWidth,
    height: rectangle.height * imageHeight,
  };
}

test('the album cells are the two locked shapes', () => {
  assert.equal(ART_TILE_ASPECT_WIDE, 88 / 63);
  assert.equal(ART_TILE_ASPECT_TALL, 88 / (2 * 63));
});

test('a one-row window cell shows the whole rectangle of every family', () => {
  for (const [id, row] of Object.entries(ART_WINDOW_FAMILIES)) {
    const view = visibleArtRect(row.rect, ART_TILE_ASPECT_WIDE, 'contain');
    assertRectNear(view, row.rect, `${id} under contain`);
  }
});

test('a two-row rectangle is tall, so its cell shows it whole', () => {
  for (const [id, row] of Object.entries(ART_FULL_ART_FAMILIES)) {
    // The shape of the cell, so the two-row tile never has to trim the painting.
    assertNear(artRectAspect(row.rect), ART_TALL_RECT_ASPECT, `${id} rectangle aspect`, 1e-3);
    assertRectNear(
      visibleArtRect(row.rect, ART_TILE_ASPECT_TALL, 'contain'),
      row.rect,
      `${id} in a two-row cell`,
    );
    // And at the shape the grid really hands the tile, which is narrower.
    for (const column of [234, 338]) {
      const box = gridBox(column, 2);
      assertNear(box.width / box.height, ART_TALL_RECT_ASPECT, `${id} box at a ${column}px column`, 0.012);
      assertRectNear(
        visibleArtRect(row.rect, box.width / box.height, 'contain'),
        row.rect,
        `${id} in a ${column}px cell`,
      );
    }
  }
});

test('no full-art family draws the name plate or the footer band', () => {
  // The tables sit on the rule on purpose, so the comparison carries a rounding lead.
  const FOOTER = 0.7 + 1e-9;
  for (const [id, row] of Object.entries(ART_FULL_ART_FAMILIES)) {
    assert.ok(row.rect.top >= 0.1 - 1e-9, `${id} starts above the name and HP line`);
    assert.ok(row.rect.top + row.rect.height <= FOOTER, `${id} reaches into the attack and footer text`);
    // The row's own promise: the picture stops above the first attack line.
    assert.ok(row.rect.top + row.rect.height <= row.firstAttack + 1e-9, `${id} reaches into the attacks`);
    assert.ok(row.firstAttack <= FOOTER + 1e-9, `${id} places its attack line below the footer`);
  }
});

/**
 * The legacy branch of the stylesheet has no `object-view-box`: it places an oversized
 * image. This is that arithmetic, checked here so the two branches of one crop
 * cannot drift apart.
 */
function placedCell(rectangle, options) {
  const styles = artTileImageStyles(rectangle, options);
  const cellWidth = options.cellWidth || 88;
  const cellAspect = options.cellAspect;
  const view = visibleArtRect(rectangle, cellAspect, options.fit);
  const cell = { width: cellWidth, height: cellWidth / cellAspect };
  const image = {
    width: (Number.parseFloat(styles.width) / 100) * cellWidth,
    height: ((Number.parseFloat(styles.width) / 100) * cellWidth) / ART_CUT_CARD_RATIO,
  };
  return {
    view,
    cell,
    image,
    offset: {
      left: (Number.parseFloat(styles.left) / 100) * cell.width,
      top: (Number.parseFloat(styles.top) / 100) * cell.height,
    },
  };
}

test('a placed image covers the cell with the region the helper names', () => {
  for (const [id, row] of Object.entries(ART_WINDOW_FAMILIES)) {
    const box = placedCell(row.rect, { cellAspect: ART_TILE_ASPECT_WIDE, fit: 'cover', cellWidth: 88 });
    assertNear(box.image.width * box.view.width, box.cell.width, `${id} cover width`);
    assertNear(box.image.height * box.view.height, box.cell.height, `${id} cover height`);
    assertNear(
      box.offset.left + box.image.width * (box.view.left + box.view.width / 2),
      box.cell.width / 2,
      `${id} cover centre x`,
    );
    assertNear(
      box.offset.top + box.image.height * (box.view.top + box.view.height / 2),
      box.cell.height / 2,
      `${id} cover centre y`,
    );
  }
});

test('a two-row cell is placed from the box it was given, not from a ratio', () => {
  // The album grid's two-row box is not the aspect the helper names, so the picture
  // is placed from the box. These are the numbers the CSS works from.
  const album = artRectFor({ name: 'Victini V', set: 'Battle Styles', number: '144/163' }, { surface: 'album' });
  assert.equal(album.fit, 'contain');
  assertRectNear(album.visible, album.rect, 'the cell shows its rectangle whole');
  for (const [id, row] of Object.entries(ART_FULL_ART_FAMILIES)) {
    for (const column of [234, 338]) {
      const box = gridBox(column, 2);
      const placed = boxPlacement(row.rect, box);
      assert.ok(placed.width <= box.width + 0.01, `${id} at ${column}px overflows sideways`);
      assert.ok(placed.height <= box.height + 0.01, `${id} at ${column}px overflows downward`);
      assertNear(placed.left + placed.width / 2, box.width / 2, `${id} at ${column}px centre x`, 0.01);
      assertNear(placed.top + placed.height / 2, box.height / 2, `${id} at ${column}px centre y`, 0.01);
      // One axis fills the cell, and the other loses so little that no band shows.
      assert.ok(placed.width / box.width >= 0.98, `${id} at ${column}px wastes width`);
      assert.ok(placed.height / box.height >= 0.98, `${id} at ${column}px wastes height`);
      assertNear(artRectAspect(row.rect), box.width / box.height, `${id} at ${column}px`, 0.012);
    }
  }
});

test('the legacy placement and the box placement agree while the box is the cell', () => {
  // The album's one-row cell is exactly the shape the helper names, so the negative
  // offsets and the container-unit placement must land on the same picture.
  for (const [id, row] of Object.entries(ART_WINDOW_FAMILIES)) {
    const placed = placedCell(row.rect, { cellAspect: ART_TILE_ASPECT_WIDE, fit: 'contain', cellWidth: 88 });
    const box = { width: 88, height: 88 / ART_TILE_ASPECT_WIDE };
    const measured = boxPlacement(row.rect, box);
    assertNear(placed.offset.left + placed.image.width * row.rect.left, measured.left, `${id} left`, 0.02);
    assertNear(placed.offset.top + placed.image.height * row.rect.top, measured.top, `${id} top`, 0.02);
  }
});

test('a width-fit image keeps the window rectangle centred in the cell', () => {
  for (const [id, row] of Object.entries(ART_WINDOW_FAMILIES)) {
    const box = placedCell(row.rect, { cellAspect: ART_TILE_ASPECT_WIDE, fit: 'contain', cellWidth: 88 });
    assertRectNear(box.view, row.rect, `${id} contained view`);
    assertNear(box.image.width * box.view.width, box.cell.width, `${id} fit width`);
    assertNear(
      box.offset.left + box.image.width * (box.view.left + box.view.width / 2),
      box.cell.width / 2,
      `${id} fit centre x`,
    );
    assertNear(
      box.offset.top + box.image.height * (box.view.top + box.view.height / 2),
      box.cell.height / 2,
      `${id} fit center y`,
    );
    // The picture is inside the cell, never spilling past its top or bottom.
    assert.ok(box.image.height >= box.cell.height - 0.02, `${id} leaves an empty band`);
  }
});

test('the style contract carries the rectangle, the region and the shape', () => {
  const card = windowCard({ set: 'Base Set', name: 'Alakazam', number: '55574' });
  const cut = artRectFor(card, { surface: 'album' });
  const vars = artCutVars(card, 'album');
  const expected = artTileStyles(cut.rect, { cellAspect: cut.cellAspect, fit: cut.fit });
  assert.deepEqual(vars, expected);
  for (const name of [
    '--art-left', '--art-top', '--art-width', '--art-height',
    '--art-view-left', '--art-view-top', '--art-view-width', '--art-view-height',
    '--art-fit', '--art-position', '--art-cell-aspect', '--card-ratio',
  ]) {
    assert.ok(name in vars, `${name} is missing`);
    assert.ok(Number.isFinite(vars[name]) || typeof vars[name] === 'string', `${name} is not a style value`);
  }
  assert.equal(vars['--art-fit'], 'contain');
  assert.equal(vars['--card-ratio'], Math.round(ART_CUT_CARD_RATIO * 1e6) / 1e6);
});

test('a contain cell reports the region as the rectangle it shows', () => {
  // The hover silhouette layers are placed by the rectangle, so a cell that crops
  // would lift the Pokemon out of where the cut put it.
  const card = windowCard({ set: 'Base Set', name: 'Alakazam', number: '55574' });
  const vars = artCutVars(card, 'album');
  assert.equal(vars['--art-view-left'], vars['--art-left']);
  assert.equal(vars['--art-view-top'], vars['--art-top']);
  assert.equal(vars['--art-view-width'], vars['--art-width']);
  assert.equal(vars['--art-view-height'], vars['--art-height']);
});

test('an auto surface takes the rectangle own shape and crops nothing', () => {
  for (const [id, row] of Object.entries(ART_FULL_ART_FAMILIES)) {
    const vars = artTileStyles(row.rect, { cellAspect: 0, fit: 'cover' });
    assertRectNear(
      {
        left: vars['--art-view-left'],
        top: vars['--art-view-top'],
        width: vars['--art-view-width'],
        height: vars['--art-view-height'],
      },
      row.rect,
      `${id} on an auto box`,
      1e-6,
    );
    assert.match(vars['aspect-ratio'], /^[\d.]+ \/ [\d.]+$/);
    const ratio = vars['aspect-ratio'].split(' / ').map(Number);
    assertNear(ratio[0] / ratio[1], (row.rect.width * ART_CUT_CARD_RATIO) / row.rect.height, `${id} auto aspect`, 1e-3);
    assertNear(Number(vars['--art-cell-aspect']), (row.rect.width * ART_CUT_CARD_RATIO) / row.rect.height, `${id} cell aspect`, 1e-3);
  }
});

test('a card row rectangle replaces the family numbers', () => {
  const card = windowCard({ set: 'Base Set', name: 'Alakazam', artRect: '132 176 736 276' });
  const cut = artRectFor(card, { surface: 'album' });
  assertRectNear(cut.rect, rect(0.132, 0.176, 0.736, 0.276), 'row rectangle');
  assert.equal(cut.source, 'card');
  assert.equal(cut.status, 'card');
  assert.equal(cut.note, 'rectangle from the card row');
  assert.equal(artFamiliesFor(card).source, 'card');
});

test('a row rectangle is read from either spelling of the field', () => {
  assertRectNear(parseArtRect('100 200 800 400'), rect(0.1, 0.2, 0.8, 0.4), 'spaced');
  assertRectNear(parseArtRect('100,200,800,400'), rect(0.1, 0.2, 0.8, 0.4), 'commaed');
  assertRectNear(parseArtRect([100, 200, 800, 400]), rect(0.1, 0.2, 0.8, 0.4), 'arrayed');
  assertRectNear(
    artRectFor(windowCard({ set: 'Base Set', art_rect: '100 200 800 400' }), { surface: 'album' }).rect,
    rect(0.1, 0.2, 0.8, 0.4),
    'snake_case row',
  );
  assertRectNear(
    artRectFor(windowCard({ set: 'Base Set', artRect: '100 200 800 400' }), { surface: 'album' }).rect,
    rect(0.1, 0.2, 0.8, 0.4),
    'camelCase row',
  );
});

test('a row rectangle that is not a sane crop is ignored', () => {
  const rejected = [
    '',
    null,
    undefined,
    0,
    'nope',
    '86 126 828',
    '86 126 828 338 0',
    '0.086 0.126 0.828 0.338',
    '-10 0 800 400',
    '0 0 1200 400',
    '600 0 500 400',
    '0 600 800 500',
    '0 0 150 500',
    '0 0 500 50',
    [0, 0, 1000, 90],
    // A whole card is not a picture: the width bound.
    '0 0 1000 100',
    '0 0 990 300',
    '0 100 1000 500',
    // … and neither is one that starts on the name line or ends in the rules text.
    '0 20 900 300',
    '0 800 800 100',
    '0 0 900 900',
    '0 0 900 700',
    '0 600 800 300',
  ];
  for (const value of rejected) {
    assert.equal(parseArtRect(value), null, `${JSON.stringify(value)} must not be drawn`);
  }
  // The edges of the allowed box: the whole width minus the bound, the minimum height,
  // the first line below the name and the last line above the attacks.
  assertRectNear(parseArtRect('0 50 979 100'), rect(0, 0.05, 0.979, 0.1), 'widest and shallowest');
  assert.equal(parseArtRect('0 50 980 100'), null, 'at the whole-card width');
  assertRectNear(parseArtRect('0 50 900 750'), rect(0, 0.05, 0.9, 0.75), 'deepest');
  assert.equal(parseArtRect('0 50 900 751'), null, 'past the last line above the attacks');
  assert.equal(parseArtRect('0 0 900 200'), null, 'starting on the name line');

  const card = windowCard({ set: 'Base Set', name: 'Alakazam', artRect: '0 0 150 900' });
  const cut = artRectFor(card, { surface: 'album' });
  assert.equal(cut.source, 'family');
  assert.equal(cut.family, 'wotc');
  assertRectNear(cut.rect, ART_WINDOW_FAMILIES.wotc.rect, 'fallback rectangle');
});

test('a row rectangle too narrow for the cell is left to the family', () => {
  // `contain` cannot show a portrait rectangle in a landscape cell without bands, and
  // the other branch would crop it: the two browsers would draw different pictures.
  const card = windowCard({ set: 'Base Set', name: 'Alakazam', artRect: '300 200 400 600' });
  const cut = artRectFor(card, { surface: 'album' });
  assert.ok(artRectAspect(parseArtRect('300 200 400 600')) < ART_TILE_ASPECT_WIDE, 'the row is narrower than the cell');
  assert.equal(cut.source, 'family');
  assert.equal(cut.status, 'measured');
  assertRectNear(cut.rect, ART_WINDOW_FAMILIES.wotc.rect, 'family rectangle kept');
  // On an auto box the same row is drawn: nothing about the cell contradicts it.
  assert.equal(artRectFor(card, { shape: 'auto' }).source, 'card');
});

test('POP Series 2 wears the frame of its own printing, not the era it sorts under', () => {
  const venusaur = windowCard({ set: 'POP Series 2', name: 'Venusaur', number: '009/017' });
  const families = artFamiliesFor(venusaur);
  assert.equal(families.window, 'pop-1-5');
  assert.equal(ART_WINDOW_FAMILIES['pop-1-5'].status, 'provisional');
  const bulbasaur = windowCard({ set: 'POP Series 6', name: 'Bulbasaur', number: '001/017' });
  assert.equal(artFamiliesFor(bulbasaur).window, 'dp');
});

test('the 2006–2007 EX batch reads the late EX window', () => {
  const charizard = windowCard({ set: 'EX Dragon', name: 'Charizard', number: '100/108' });
  assert.equal(artFamiliesFor(charizard).era, 'EX');
  assert.equal(artFamiliesFor(charizard).window, 'ex-late');
  const deoxys = windowCard({ set: 'Deoxys', name: 'Deoxys', number: '031/031' });
  assert.equal(artFamiliesFor(deoxys).window, 'ex-late');
  const emerald = windowCard({ set: 'EX Emerald', name: 'Blaziken', number: '105/106' });
  assert.equal(artFamiliesFor(emerald).window, 'ex-early');
  const seen = windowCard({ set: 'EX Team Rocket Returns', name: 'Pikachu', number: '14/109' });
  assert.equal(artFamiliesFor(seen).window, 'ex-early');
});

test('an unmeasured family borrows the numbers of the row it was carried from', () => {
  const borrowers = [
    ['window', 'ex-late', 'ex-early'],
    ['window', 'pop-1-5', 'ex-early'],
    ['window', 'hgss', 'dp'],
    ['window', 'bw', 'modern'],
    ['window', 'xy', 'modern'],
    ['window', 'jp-promo', 'modern'],
  ];
  for (const [table, id, drawn] of borrowers) {
    const row = table === 'window' ? ART_WINDOW_FAMILIES[id] : ART_FULL_ART_FAMILIES[id];
    assert.equal(row.status, 'provisional', `${id} is an estimate`);
    assert.equal(row.inherits, drawn, `${id} is carried by ${drawn}`);
    const family = drawnFamily(id, table === 'window' ? ART_WINDOW_FAMILIES : ART_FULL_ART_FAMILIES);
    assert.equal(family.id, drawn, `${id} draws ${drawn}`);
    assert.equal(family.borrowed, true, `${id} is not measured`);
    assertRectNear(family.row.rect, (table === 'window' ? ART_WINDOW_FAMILIES : ART_FULL_ART_FAMILIES)[drawn].rect, `${id} numbers`);
    const cut = artRectFor(windowCard({ set: 'EX Dragon' }), { surface: 'album' });
    assert.equal(cut.window, 'ex-late');
    assert.equal(cut.family, 'ex-early');
    assert.equal(cut.status, 'provisional');
    assert.match(cut.note, /not measured yet/);
  }
});

test('a set rule nobody has measured yet keeps the era frame it drew before', () => {
  // The later EX batch is named for these subsets, but that row is an estimate: the
  // titles keep the window they wore until the batch is measured on a scan.
  const skies = windowCard({ set: 'Evolving Skies' });
  assert.equal(artFamiliesFor(skies).window, 'ex-late');
  assert.equal(artFamiliesFor(skies).windowFrom, 'set');
  const cut = artRectFor(skies, { surface: 'album' });
  assert.equal(cut.family, 'swsh');
  assert.equal(cut.status, 'provisional');
  assertRectNear(cut.rect, ART_WINDOW_FAMILIES.swsh.rect, 'the era window it drew before');
  assert.match(cut.note, /Draws the measured swsh frame/);
  // A measured row does replace the era's numbers: naming a frame is the point.
  const stormfront = windowCard({ set: 'Stormfront' });
  assert.equal(artFamiliesFor(stormfront).window, 'dp');
  assertRectNear(
    artRectFor(stormfront, { surface: 'album' }).rect,
    ART_WINDOW_FAMILIES.dp.rect,
    'the DP frame Stormfront wears',
  );
});

test('the subset titles an era cannot name are named by rule', () => {
  for (const [set, family] of [
    ['Stormfront', 'dp'],
    ['Fusion Strike', 'sv'],
    ['Ranger Invasion', 'sv'],
    ['Red Slab', 'ex-late'],
    ['Blue Slab', 'ex-late'],
    ['Evolving Skies', 'ex-late'],
    ['Dark Malers', 'ex-late'],
    ['Aqua Misers', 'ex-late'],
    ['EX 2', 'ex-late'],
    ['Battle Async', 'pop-1-5'],
    ['Black Bolt', 'bw'],
    ['White Flare', 'bw'],
    ['Mysterious Rhyme', 'ex-early'],
    ['Legend Clash', 'ex-early'],
    ['Flash of Fire', 'swsh'],
    ['Battle Styles', 'sv'],
    ['Perfect Pokedex', 'sv'],
    ['Paldea', 'sv'],
    ['Ancient Triumphant', 'sv'],
    ['Future Flash', 'sv'],
    ['My Hi-Tech Legacy', 'sv'],
  ]) {
    assert.ok(ART_WINDOW_FAMILIES[family], `${set} names a row that exists`);
    assert.equal(artFamiliesFor(windowCard({ set })).window, family, `${set} is named`);
  }
});

/**
 * Every title in the era data drew one of these rectangles before the family tables
 * existed, and every one of them was measured on a scan. A tile that already fitted
 * must draw the same numbers today: an estimate may name a family, never move a tile.
 */
const BEFORE_WINDOW_RECTS = {
  Original: ART_WINDOW_FAMILIES.wotc.rect,
  'Legendary Collection': ART_WINDOW_FAMILIES.wotc.rect,
  'VS / web': ART_WINDOW_FAMILIES.wotc.rect,
  Neo: ART_WINDOW_FAMILIES.neo.rect,
  'e-Card': ART_WINDOW_FAMILIES.ecard.rect,
  // The 2003–2005 EX frame, measured on EX Emerald, is what the whole block drew.
  EX: ART_WINDOW_FAMILIES['ex-early'].rect,
  'Diamond & Pearl': ART_WINDOW_FAMILIES.dp.rect,
  Platinum: ART_WINDOW_FAMILIES.dp.rect,
  'HeartGold & SoulSilver': ART_WINDOW_FAMILIES.dp.rect,
  'Call of Legends': ART_WINDOW_FAMILIES.dp.rect,
  'Black & White': ART_WINDOW_FAMILIES.modern.rect,
  XY: ART_WINDOW_FAMILIES.modern.rect,
  'Sun & Moon': ART_WINDOW_FAMILIES.modern.rect,
  'Sword & Shield': ART_WINDOW_FAMILIES.modern.rect,
  'Scarlet & Violet': ART_WINDOW_FAMILIES.modern.rect,
  'Mega Evolution': ART_WINDOW_FAMILIES.modern.rect,
  Other: ART_WINDOW_FAMILIES.modern.rect,
};

test('no catalog title that drew a measured frame draws other numbers now', () => {
  assert.deepEqual(
    Object.keys(ART_ERA_WINDOW_FAMILIES).sort(),
    Object.keys(BEFORE_WINDOW_RECTS).sort(),
    'every era the resolver can name has a before number to compare with',
  );
  const moved = [];
  let checked = 0;
  for (const era of TCG_ERA_CATALOG) {
    for (const field of ['en', 'jp', 'cn', 'extras']) {
      for (const name of era[field] || []) {
        const cut = artRectFor(windowCard({ set: name }), { surface: 'album' });
        // A card with no painting is drawn from the band, not from a window family.
        if (cut.family === 'painting') continue;
        const expected = BEFORE_WINDOW_RECTS[cut.era] || ART_WINDOW_FAMILIES.modern.rect;
        checked += 1;
        for (const key of RECT_KEYS) {
          if (Math.abs(cut.rect[key] - expected[key]) > 0.5 / 100) {
            moved.push(`${name} (${cut.era || 'no era'}): ${key} ${cut.rect[key]} was ${expected[key]}`);
            break;
          }
        }
      }
    }
  }
  assert.ok(checked > 500, `the sweep should cover the catalog, saw ${checked}`);
  assert.deepEqual(moved, [], 'no title moved off the frame it drew before');
});

test('a title no era matches is reported as a fallback, never as measured', () => {
  const cut = artRectFor(windowCard({ set: 'Retail Exclusive Promos' }), { surface: 'album' });
  assert.equal(cut.era, '');
  assert.equal(cut.window, 'modern');
  assert.equal(cut.status, 'fallback');
  assert.notEqual(cut.status, 'measured');
  assertRectNear(cut.rect, ART_WINDOW_FAMILIES.modern.rect, 'reference window');
});

test('a Japanese print no era matched wears the promo frame', () => {
  const promo = windowCard({ set: 'S-P Promos', number: '061/S-P', nationality: 'Japanese' });
  assert.equal(artFamiliesFor(promo).era, '');
  assert.equal(artFamiliesFor(promo).window, 'jp-promo');
  // … borrowing the reference numbers until that frame is measured.
  const cut = artRectFor(promo, { surface: 'album' });
  assert.equal(cut.family, 'modern');
  assert.equal(cut.status, 'provisional');
  assertRectNear(cut.rect, ART_WINDOW_FAMILIES.modern.rect, 'borrowed numbers');
  const deckKit = windowCard({ set: 'Deck Kit 1', number: '1', nationality: 'Japanese' });
  assert.equal(artFamiliesFor(deckKit).window, 'jp-promo');
  // A Japanese print whose era does match keeps that era's measured frame.
  const mep = windowCard({ set: 'M-P Promos', number: '042/086', nationality: 'Japanese' });
  assert.equal(artFamiliesFor(mep).era, 'Mega Evolution');
  assert.equal(artFamiliesFor(mep).window, 'sv');
  assertRectNear(artRectFor(mep, { surface: 'album' }).rect, ART_WINDOW_FAMILIES.sv.rect, 'era frame kept');
});

test('a half-art override beats a set rule, and only on a card that is one', () => {
  const amazing = {
    name: 'Umbreon',
    set: 'Twilight Masquerade',
    number: 'Amazing Rare | 202/167',
    artLayout: 'bleed',
  };
  assert.equal(artFamiliesFor(amazing).layout, 'halfart');
  assert.equal(artFamiliesFor(amazing).window, 'amazing-rare');
});

test('a Tag Team name takes the tag-team painting rectangle', () => {
  const card = {
    name: 'Celebi & Venusaur GX',
    set: 'Tag Team GX: Tag All Stars',
    number: 'Secret Rare | 217/173',
    artLayout: 'bleed',
  };
  const families = artFamiliesFor(card);
  assert.equal(families.layout, 'bleed');
  assert.equal(families.fullArt, 'tag-team');
  const cut = artRectFor(card, { surface: 'album' });
  assert.equal(cut.tall, true);
  assert.equal(cut.family, 'tag-team');
  assert.equal(cut.fit, 'contain');
  assertRectNear(cut.rect, ART_FULL_ART_FAMILIES['tag-team'].rect, 'tag team rectangle');
  // Both subjects stay in the frame: the cell shows the rectangle it chose.
  assertRectNear(cut.visible, cut.rect, 'the whole painting is shown');
  assert.ok(
    cut.rect.top + cut.rect.height <= ART_FULL_ART_FAMILIES['tag-team'].firstAttack,
    'the picture stops above the energy row of the left-hand card',
  );
});

test('a Base Set card reads the Original-era window', () => {
  const card = windowCard({ set: 'Base Set', name: 'Bulbasaur', number: '1/102' });
  const families = artFamiliesFor(card);
  assert.equal(families.era, 'Original');
  assert.equal(families.window, 'wotc');
  const cut = artRectFor(card, { surface: 'album' });
  assert.equal(cut.tall, false);
  assert.equal(cut.fit, 'contain');
  assertRectNear(cut.visible, cut.rect, 'window shows whole');
  assertRectNear(artCutFor(card, 'album'), ART_WINDOW_FAMILIES.wotc.rect, 'window cut');
});

test('a bleed painting on the album is cropped by the full-art family', () => {
  const cases = [
    [{ name: 'Victini V', set: 'Battle Styles', number: 'Ultra Rare | 144/163' }, 'v-vmax'],
    [{ name: 'Silvally GX', set: 'Cosmic Eclipse', number: 'Full-Art | 227/236' }, 'gx-ex'],
    [{ name: 'Charizard ex', set: 'Twilight Masquerade', number: 'Special Illustration Rare | 201/167' }, 'special-illustration'],
    [{ name: 'Moltres', set: 'Silver Tempest', number: 'Illustration Rare | 182/195' }, 'illustration'],
  ];
  for (const [card, family] of cases) {
    assert.equal(isFeatureAlbumArt(card), true, `${card.name} fills the album tile`);
    assert.equal(isLandscapePrintName(card.name), false, `${card.name} does not rotate`);
    assert.equal(isItemAlbumCard(card), false, `${card.name} is not an energy or a stadium`);
    assert.equal(artFamiliesFor(card).fullArt, family, `${card.name} full-art family`);
    const cut = artRectFor(card, { surface: 'album' });
    assert.equal(cut.tall, true, `${card.name} takes the two-row cell`);
    assertRectNear(cut.rect, ART_FULL_ART_FAMILIES[family].rect, `${card.name} rectangle`);
  }
});

test('the two-row cell is decided by the helper, as the tiles decide it', () => {
  // CardTile and ArtworkPile put a card in the two-row cell when its print is a
  // painting that does not rotate. `artRectFor` must reach the same answer on its own,
  // or the class and the crop would disagree.
  const cards = [
    { name: 'Victini V', set: 'Battle Styles', number: '144/163', artLayout: 'bleed' },
    { name: 'Faba', set: 'Ultra Prism', number: '154/156', artLayout: 'bleed', supertype: 'Trainer' },
    { name: 'Moltres LEGEND', set: 'Majestic Dawn', number: '90/106', artLayout: 'bleed' },
    { name: 'Alakazam', set: 'Base Set', number: '55574', artLayout: 'window' },
    { name: 'Pokémon Center', set: 'Sword & Shield', number: '186/216', artLayout: 'item' },
    { name: 'Umbreon VMAX', set: 'Umbreon VMAX', number: '162/203', artLayout: 'halfart' },
  ];
  for (const card of cards) {
    const tileAsksForTall = !isLandscapePrintName(card.name) && isFeatureAlbumArt(card);
    assert.equal(
      artRectFor(card, { surface: 'album' }).tall,
      tileAsksForTall,
      `${card.name} two-row cell`,
    );
  }
});

test('a trainer painting is cropped away from its name bar and rules box', () => {
  const card = {
    name: 'Faba',
    set: 'Ultra Prism',
    number: 'Ultra Rare | 154/156',
    supertype: 'Trainer',
    artLayout: 'bleed',
  };
  const families = artFamiliesFor(card);
  assert.equal(families.fullArt, 'trainer');
  const cut = artRectFor(card, { surface: 'album' });
  assertRectNear(cut.rect, ART_FULL_ART_FAMILIES.trainer.rect, 'trainer rectangle');
});

/**
 * `docs/handoff/compact-c1/fixtures/artist-arita.json`, one row's class fields as the
 * catalog sends them. Every row of that fixture carries `card_type` "Trading card";
 * none carries a supertype.
 */
const ARITA_ROW = {
  name: 'Venusaur',
  set: 'Pokémon Card Game Classic: Venusaur & Lugia ex Deck',
  number: '003/032',
  rarity: 'Fixed',
  card_type: 'Trading card',
  product_type: 'card',
  art_layout: 'bleed',
  nationality: 'japanese',
  trainer_name: '',
};

test('a catalog row type is not a card class', () => {
  const families = artFamiliesFor(ARITA_ROW);
  assert.equal(families.layout, 'bleed', 'the row does say it is a painting');
  assert.notEqual(families.fullArt, 'trainer', 'Trading card is not a trainer class');
  // A product kind says the same thing about a listing, not about the card.
  assert.notEqual(
    artFamiliesFor({ ...ARITA_ROW, kind: 'Singles' }).fullArt,
    'trainer',
    'kind is a product kind',
  );
  // Only a stated class does, and the row above carries none: it falls to the band.
  assert.equal(families.fullArt, 'default');
  assert.equal(
    artFamiliesFor({ ...ARITA_ROW, supertype: 'Pokémon' }).fullArt,
    'default',
    'a stated Pokémon supertype is not a trainer either',
  );
  assert.equal(
    artFamiliesFor({ ...ARITA_ROW, supertype: 'Trainer' }).fullArt,
    'trainer',
    'a stated Trainer supertype is',
  );
});

test('an energy or stadium tile is a trainer picture by its layout', () => {
  const card = { name: 'Telepathic Psychic Energy', set: 'Cosmic Eclipse', number: '183/236' };
  assert.equal(artFamiliesFor(card).layout, 'item');
  assert.equal(artFamiliesFor(card).fullArt, 'trainer');
});

test('an Amazing Rare keeps the halfart window instead of a painting', () => {
  const card = { name: 'Umbreon', set: 'Umbreon VMAX', number: 'Amazing Rare | 162/203', artLayout: 'bleed' };
  const families = artFamiliesFor(card);
  assert.equal(families.layout, 'halfart');
  assert.equal(families.window, 'amazing-rare');
  assert.equal(families.fullArt, null);
  const cut = artRectFor(card, { surface: 'album' });
  assert.equal(cut.tall, false);
  assertRectNear(cut.rect, ART_WINDOW_FAMILIES['amazing-rare'].rect, 'halfart rectangle');
  assert.equal(ART_WINDOW_FAMILIES['amazing-rare'].status, 'provisional');
});

test('a landscape print rotates and never takes the two-row cell', () => {
  const name = 'Moltres LEGEND';
  assert.equal(isLandscapePrintName(name), true);
  const card = { name, set: 'Majestic Dawn', number: '90/106' };
  assert.equal(artFamiliesFor(card).layout, 'landscape');
  assert.equal(isFeatureAlbumArt(card), true);
  assert.equal(artRectFor(card, { surface: 'album' }).tall, false);
  assert.equal(artRectFor({ name, set: 'Majestic Dawn' }, { surface: 'album' }).tall, false);
});

test('every set name in the era data resolves to a family', () => {
  const names = new Set();
  for (const era of TCG_ERA_CATALOG) {
    for (const field of ['en', 'jp', 'cn', 'extras']) {
      for (const name of era[field] || []) names.add(name);
    }
  }
  assert.ok(names.size > 150, `the era catalog should be wide, saw ${names.size}`);
  const unmatched = [];
  for (const name of names) {
    const families = artFamiliesFor({ name: 'Pikachu', set: name });
    assert.ok(ART_WINDOW_FAMILIES[families.window], `${name} → ${families.window} is not a family`);
    assert.ok(
      isMeasuredRow(families.window) || ART_WINDOW_FAMILIES[families.window].inherits,
      `${name} → ${families.window} is an estimate with no row to borrow from`,
    );
    if (!families.era) unmatched.push(name);
    if (families.era) {
      assert.ok(TCG_ERA_ORDER.includes(families.era), `${name} → ${families.era} is not an era`);
    }
  }
  assert.deepEqual(unmatched, [], 'every set name in the catalog carries an era');
});

function isMeasuredRow(id) {
  return ART_WINDOW_FAMILIES[id]?.status === 'measured';
}

test('a painting band is what every non-album tile of a painting draws', () => {
  const bleed = { name: 'Victini V', set: 'Battle Styles', number: 'Ultra Rare | 144/163' };
  // A desk row thumb shows the band whole; the shop and suggestion boxes crop to fill.
  const fits = { shop: 'cover', suggest: 'cover', 'artist-thumb': 'contain' };
  for (const surface of Object.keys(fits)) {
    const cut = artRectFor(bleed, { surface });
    assertRectNear(cut.rect, ART_RECT_PAINTING, `${surface} band`);
    assertRectNear(cut.rect, ART_CUT_BLEED_THUMB, `${surface} band is the exported constant`);
    assert.equal(cut.family, 'painting', `${surface} says where its numbers came from`);
    assert.equal(cut.tall, false, `${surface} has no two-row cell`);
    // The band is derived so the cell fills the tile, never measured on a frame.
    assert.equal(cut.status, 'provisional', `${surface} band is an estimate`);
    assert.equal(cut.cellAspect, ART_TILE_ASPECT_WIDE, `${surface} is one fixed box for every card`);
    assert.equal(cut.fit, fits[surface], `${surface} fit`);
    // The band is the cell's own shape, so both answers draw the same picture: a cover
    // cell only clips a rounding sliver off it.
    assertRectNear(cut.visible, cut.rect, `${surface} band fills its box`, 1e-3);
  }
  // An `auto` box has no cell aspect of its own: the rectangle sets the box.
  const auto = artRectFor(bleed, { shape: 'auto' });
  assert.equal(auto.cellAspect, 0);
  assert.equal(auto.fit, 'cover');
  assertRectNear(auto.rect, ART_RECT_PAINTING, 'auto band');
  // Only the album's own cell asks the rectangle, and it is the painting family.
  const album = artRectFor(bleed, { surface: 'album' });
  assert.equal(album.family, 'v-vmax');
  assertRectNear(album.rect, ART_FULL_ART_FAMILIES['v-vmax'].rect, 'album painting');
  assert.equal(album.cellAspect, ART_TILE_ASPECT_TALL);
  // A framed card keeps its window family on every surface.
  const framed = artRectFor(windowCard({ set: 'Base Set', name: 'Alakazam' }), { surface: 'shop' });
  assertRectNear(framed.rect, ART_WINDOW_FAMILIES.wotc.rect, 'shop window');
  assert.equal(framed.family, 'wotc');
  assert.equal(framed.cellAspect, ART_TILE_ASPECT_WIDE);
  assert.equal(framed.fit, 'cover');
});

test('the album window tile never gets a cover band, and the thumb keeps contain', () => {
  const framed = windowCard({ set: 'Base Set', name: 'Alakazam', number: '55574' });
  const cut = artRectFor(framed, { surface: 'album' });
  assert.equal(cut.fit, 'contain');
  assertRectNear(cut.visible, cut.rect, 'window shows the whole rectangle');
  assertRectNear(artCutFor(framed, 'album'), ART_WINDOW_FAMILIES.wotc.rect, 'album window cut');
});

test('the crop lives in one stylesheet that both bundles import', () => {
  const crop = readFileSync(new URL('./art-cut.css', import.meta.url), 'utf8');
  const market = readFileSync(new URL('./styles.css', import.meta.url), 'utf8');
  const landing = readFileSync(new URL('../../home/home.css', import.meta.url), 'utf8');
  const island = readFileSync(new URL('../../solid/src/landing/LandingSearch.jsx', import.meta.url), 'utf8');
  assert.ok(market.includes('@import "./art-cut.css"'), 'the marketplace bundle imports the crop');
  assert.ok(/import '@market\/art-cut\.css';/.test(island), 'the landing island imports the crop');
  // One copy of the arithmetic: no page stylesheet repeats a number or places a crop.
  for (const [name, css] of [['styles.css', market], ['home.css', landing]]) {
    assert.ok(!css.includes('--art-left:'), `${name} repeats no rectangle`);
    // A hover pop-out may ask what `object-view-box` does; declaring the crop's own
    // numbers is the part that must live once.
    assert.ok(!/--art-(?:view-[a-z]+|fit|position|cell-aspect|card-ratio)\s*:/.test(css), `${name} places no crop of its own`);
  }
  // The two-row cell is placed from its own box, in container units, and the box is
  // the only thing that decides it: the cell's named aspect is not read.
  assert.match(crop, /container-type: size/);
  assert.ok(crop.includes('100cqw / var(--art-width)'), 'the tall placement starts from the rectangle');
  assert.equal(
    (crop.match(/min\(100cqw \/ var\(--art-width\), 100cqh \* var\(--card-ratio\) \/ var\(--art-height\)\)/g) || []).length,
    2,
    'the three min() expressions are one number written twice for left and top',
  );
  // The whole-card placeholder and the un-cut scan are never cropped.
  assert.match(crop, /img:not\(\.art-figure-layer\):not\(\.art-clean-base\):not\(\.missing-card\)/);
  // A shop row keeps its fixed thumbnail box: only a tile the helper cut is cropped.
  assert.match(market, /\.shop-card img:not\(\.art-cut img\)/);
  // The review sheet's tall box is the grid's own box: two tracks and the row gap, so
  // a test of the sheet cannot read a box the album never hands a tile.
  assert.match(market, /\.cuts-tile \.tile-album\.tile-tall\s*\{[^}]*126 \/ 88[^}]*--cuts-gap/);
});
