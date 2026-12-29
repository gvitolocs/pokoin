import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  ART_CUT_BLEED_THUMB,
  ART_CUT_CARD_RATIO,
  ART_RECT_PAINTING,
  ART_TILE_ASPECT_TALL,
  ART_TILE_ASPECT_WIDE,
  artCardBox,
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
 * centred in it. That rule writes this one number once, as `--art-card-wide`, and reads
 * it for the box, the left and the top.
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

test('every full-art row is the whole painting inside the printed border', () => {
  for (const [id, row] of Object.entries(ART_FULL_ART_FAMILIES)) {
    const { left, top, width, height } = row.rect;
    assert.ok(height >= 0.9, `${id} cuts the bottom off the painting`);
    assert.ok(width >= 0.85, `${id} cuts the sides off the painting`);
    assert.ok(left >= 0 && top >= 0, `${id} starts outside the card`);
    assert.ok(left + width <= 1 && top + height <= 1, `${id} runs off the card`);
    assertNear(left + width / 2, 0.5, `${id} across the card`, 0.002);
    assertNear(top + height / 2, 0.5, `${id} down the card`, 0.002);
    // A scan is of the card, so the painting starts inside its printed border.
    assert.ok(top >= 0.02, `${id} starts above the printed border`);
    assert.ok(left >= 0.04, `${id} starts outside the printed border`);
    assertNear(artRectAspect(row.rect), ART_TALL_RECT_ASPECT, `${id} rectangle aspect`, 1e-3);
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

test('a full art fills its two-row tile with the whole painting', () => {
  // One card per full-art family, reusing the fixtures the family tests above use.
  const cards = [
    ['tag-team', { name: 'Celebi & Venusaur GX', set: 'Tag Team GX: Tag All Stars', number: 'Secret Rare | 217/173', artLayout: 'bleed' }],
    ['gx-ex', { name: 'Silvally GX', set: 'Cosmic Eclipse', number: 'Full-Art | 227/236' }],
    ['v-vmax', { name: 'Victini V', set: 'Battle Styles', number: 'Ultra Rare | 144/163' }],
    ['ex-modern', { name: 'Gardevoir ex', set: 'Twilight Masquerade', number: '130/162', artLayout: 'bleed' }],
    ['illustration', { name: 'Moltres', set: 'Silver Tempest', number: 'Illustration Rare | 182/195' }],
    ['special-illustration', { name: 'Charizard ex', set: 'Twilight Masquerade', number: 'Special Illustration Rare | 201/167' }],
    ['trainer', { name: 'Faba', set: 'Ultra Prism', number: 'Ultra Rare | 154/156', supertype: 'Trainer', artLayout: 'bleed' }],
    ['default', ARITA_ROW],
  ];
  // Two boxes the grid really hands a two-row tile, at a narrow and a wide column.
  for (const tile of [{ width: 230, height: 346 }, { width: 308, height: 441 }]) {
    for (const [family, card] of cards) {
      const cut = artRectFor(card, { surface: 'album' });
      const where = `${family} in a ${tile.width}x${tile.height} tile`;
      assert.equal(cut.tall, true, `${where} is not a two-row cell`);
      assert.equal(cut.fullArt, family, `${where} family`);
      assert.ok(cut.visible.width >= 0.85, `${where} shows less than the painting across`);
      assert.ok(cut.visible.height >= 0.9, `${where} shows less than the painting down`);
      const box = artCardBox(cut.rect, { cell: tile, fit: cut.fit });
      assert.ok(box.width <= 1.2 * tile.width, `${where} is blown up to ${box.width}px wide`);
      // The card covers the tile on every side, so no band of shade shows.
      assert.ok(box.left <= 0.5, `${where} leaves a band on the left`);
      assert.ok(box.top <= 0.5, `${where} leaves a band on the top`);
      assert.ok(box.left + box.width >= tile.width - 0.5, `${where} leaves a band on the right`);
      assert.ok(box.top + box.height >= tile.height - 0.5, `${where} leaves a band on the bottom`);
    }
  }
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
  assert.match(
    crop,
    /--art-card-wide: min\(\s*100cqw \/ var\(--art-view-width\),\s*100cqh \* var\(--card-ratio\) \/ var\(--art-view-height\)\s*\)/,
    'the tall cell writes its card box once, from the region the cell shows',
  );
  assert.equal(
    (crop.match(/min\(/g) || []).length,
    2,
    'the card box is written once in the cell\'s units and once in container units, never a third time',
  );
  assert.equal(
    (crop.match(/var\(--art-card-wide\)/g) || []).length,
    3,
    'its width, its left and its top read that one box',
  );
  // Which images the crop is laid on: the two that show the picture — the scan, and the
  // clean base that is that scan with the figure erased, which has to sit on the same
  // picture or the card's printed text does not dissolve under a lifting figure. Neither
  // cut-out layer is in it: an alpha map covers the card, and cropping it would clip the
  // figure that is about to lift out of it. Nor is the whole-card placeholder, which is a
  // card and not a picture cut out of one. Both halves of the crop start at the cell
  // element, so they weigh the same and a tile rule arriving after this file cannot put a
  // box on one image of a cell and a crop on another.
  assert.match(
    crop,
    /^[ \t]+span\.art-cut > img:not\(\.art-figure-layer\):not\(\.missing-card\) \{$/m,
    'the crop draws the scan and the clean base, and no cut-out layer or placeholder',
  );
  assert.ok(!crop.includes(':not(.art-clean-base)'), 'the clean base is not kept out of the crop');
  // A shop row keeps its fixed thumbnail box: only a tile the helper cut is cropped.
  assert.match(market, /\.shop-card img:not\(\.art-cut img\)/);
  // The review sheet's tall box is the grid's own box: two tracks and the row gap, so
  // a test of the sheet cannot read a box the album never hands a tile.
  assert.match(market, /\.cuts-tile \.tile-album\.tile-tall\s*\{[^}]*126 \/ 88[^}]*--cuts-gap/);
});

/**
 * Where a card actually sits under the modern crop: the rectangle is fitted into the
 * cell's own box with `--art-fit` and centred there, and the card is that picture
 * grown back to its full size. This is the box the scan shows, and every hover layer
 * has to be laid out at it, or the figure lifts off its own place in the picture.
 */
function scanCardBox(rectangle, cell, fit = 'contain') {
  const region = { width: rectangle.width * 63, height: rectangle.height * 88 };
  const scale = (fit === 'cover' ? Math.max : Math.min)(
    cell.width / region.width,
    cell.height / region.height,
  );
  const drawn = { width: region.width * scale, height: region.height * scale };
  return {
    left: (cell.width - drawn.width) / 2 - rectangle.left * 63 * scale,
    top: (cell.height - drawn.height) / 2 - rectangle.top * 88 * scale,
    width: 63 * scale,
    height: 88 * scale,
  };
}

/** The tile pixel a card point lands on, read through the box an image is laid out at. */
function tilePixel(box, point) {
  return { x: box.left + point.left * box.width, y: box.top + point.top * box.height };
}

/**
 * One box, two ways: the card box `artCardBox` returns — which is what `art-cut.css`
 * lays every image of the cell out at — is the card box the scan draws, within half a
 * CSS pixel, and the same card points land on the same tile pixels through both.
 */
function assertOneCardBox(rectangle, cell, fit, label) {
  const lifted = artCardBox(rectangle, { cell, fit });
  const drawn = scanCardBox(rectangle, cell, fit);
  for (const key of RECT_KEYS) {
    assert.ok(
      Math.abs(lifted[key] - drawn[key]) <= 0.5,
      `${label}: an image is laid out ${lifted[key]} ${key}, the scan draws it at ${drawn[key]}`,
    );
  }
  const points = [
    ['card centre', { left: 0.5, top: 0.5 }],
    ['top of the picture', { left: rectangle.left, top: rectangle.top }],
    [
      'far corner of the picture',
      { left: rectangle.left + rectangle.width, top: rectangle.top + rectangle.height },
    ],
  ];
  for (const [name, point] of points) {
    const here = tilePixel(drawn, point);
    const there = tilePixel(lifted, point);
    assertNear(there.x, here.x, `${label}: ${name} across the tile`, 0.5);
    assertNear(there.y, here.y, `${label}: ${name} down the tile`, 0.5);
  }
  return lifted;
}

test('the layers of a two-row tile stand at the scan\'s own card box', () => {
  // The crop this contract was measured on, spelled here because the geometry is the
  // subject: a 308 x 441 cell cut to 0.227, 0.1, 0.546, 0.58 of its card, and the
  // two-row box the grid hands a 308 px column. A layer sized to that cell instead of
  // to the card sits 308 wide at the offsets of a 544-wide card, which draws the figure
  // up-left of the tile.
  const measured = rect(0.227, 0.1, 0.546, 0.58);
  const cell = { width: 308, height: 441 };
  const lifted = assertOneCardBox(measured, cell, 'contain', 'a 308x441 album tile');
  assertNear(lifted.width, 544.34, 'the card is wider than the cell', 0.1);
  assertNear(lifted.height, 760.34, 'and taller by the card\'s own ratio', 0.1);
  assert.ok(lifted.left < 0 && lifted.top < 0, 'so it starts outside the cell, on both axes');
  assertOneCardBox(measured, gridBox(308, 2), 'contain', 'a two-row tile at a 308px column');
  assertOneCardBox(measured, gridBox(234, 2), 'contain', 'a two-row tile at a 234px column');
  // The same contract on the rectangle the table wears, which is the whole painting.
  const painting = ART_FULL_ART_FAMILIES.illustration.rect;
  assertOneCardBox(painting, cell, 'contain', 'the whole painting in a 308x441 album tile');
  assertOneCardBox(painting, gridBox(308, 2), 'contain', 'the whole painting at a 308px column');
  assertOneCardBox(painting, gridBox(234, 2), 'contain', 'the whole painting at a 234px column');
});

test('a one-row album tile, and a cell that trims its window, keep that one box too', () => {
  for (const [id, row] of Object.entries(ART_WINDOW_FAMILIES)) {
    for (const column of [234, 308]) {
      // A one-row album cell is a leftover rotated 90°: 88 wide to 63 high, the shape
      // the helper publishes as `--art-cell-aspect`.
      const cell = { width: column, height: column / ART_TILE_ASPECT_WIDE };
      assertOneCardBox(row.rect, cell, 'contain', `${id} in a ${column}px window tile`);
      // The shop and suggest cells trim the window to their box instead of fitting it.
      assertOneCardBox(row.rect, cell, 'cover', `${id} in a ${column}px trimmed cell`);
    }
  }
});

test('a tile that crops nothing still lays its layers on the scan', () => {
  const whole = rect(0, 0, 1, 1);
  const cells = [
    ['window', { width: 308, height: 308 / ART_TILE_ASPECT_WIDE }],
    ['two-row', gridBox(308, 2)],
  ];
  for (const [name, cell] of cells) {
    const box = assertOneCardBox(whole, cell, 'contain', `an uncropped ${name} tile`);
    // Nothing was trimmed, so the card sits inside its cell and spills over no tile.
    assert.ok(box.left >= -0.01 && box.top >= -0.01, `${name}: the card is inside the cell`);
    assert.ok(
      box.width <= cell.width + 0.01 && box.height <= cell.height + 0.01,
      `${name}: the card is no bigger than the cell`,
    );
    assertNear(box.left + box.width / 2, cell.width / 2, `${name}: centred across`);
    assertNear(box.top + box.height / 2, cell.height / 2, `${name}: centred down`);
  }
});

/** The cell an inline placement is told in percentages: a 100-wide cell, `cellAspect`
 * tall, where a `0` aspect means the cell wears the picture's own shape. */
function inlineCell(rectangle, options) {
  return artCardBox(rectangle, {
    cellAspect: Number(options.cellAspect) || artRectAspect(rectangle),
    fit: options.fit,
    cellWidth: 100,
  }).cell;
}

/**
 * The card box `artTileImageStyles` tells a component to draw itself at, read back in
 * pixels: its percentages are of the cell, which is a 100-wide one here.
 */
function imageStyleBox(rectangle, options) {
  const styles = artTileImageStyles(rectangle, options);
  const cell = inlineCell(rectangle, options);
  const percent = (value) => Number.parseFloat(value) / 100;
  return {
    left: percent(styles.left) * cell.width,
    top: percent(styles.top) * cell.height,
    width: percent(styles.width) * cell.width,
    height: (percent(styles.width) * cell.width) / ART_CUT_CARD_RATIO,
  };
}

test('the inline placement a component draws with is the same box again', () => {
  // The careers shot writes the crop into a style attribute instead of reading the
  // stylesheet, so its arithmetic has to land on the cell's one card box as well.
  for (const [id, row] of Object.entries(ART_WINDOW_FAMILIES)) {
    for (const fit of ['contain', 'cover']) {
      const options = { cellAspect: ART_TILE_ASPECT_WIDE, fit };
      const drawn = artCardBox(row.rect, { ...options, cellWidth: 100 });
      assertRectNear(imageStyleBox(row.rect, options), drawn, `${id} ${fit}`, 0.001);
    }
  }
  const illustration = ART_FULL_ART_FAMILIES.illustration.rect;
  const auto = { cellAspect: 0, fit: 'contain' };
  assertRectNear(
    imageStyleBox(illustration, auto),
    artCardBox(illustration, { cellAspect: artRectAspect(illustration), cellWidth: 100 }),
    'a cell of the picture\'s own shape',
    0.001,
  );
});

/** A CSS product or quotient, with `var()`s filled from the numbers a tile is given and
 * container units read against the cell it got: enough of the grammar to work the two
 * card-box expressions out, so the stylesheet's arithmetic is checked against the
 * helper's instead of against a copy of itself. */
function cssMath(expression, vars, cell) {
  let value = null;
  let pending = null;
  for (const token of expression.split(/([*/])/)) {
    const atom = token.trim();
    if (!atom) continue;
    if (atom === '*' || atom === '/') {
      pending = atom;
      continue;
    }
    const filled = atom
      .replace(/var\((--[\w-]+)\)/g, (_, name) => {
        assert.ok(vars[name] !== undefined, `the crop reads ${name}, which no helper writes`);
        return String(vars[name]);
      })
      .replace(/([\d.]+)cqw/g, (_, size) => String((Number(size) * cell.width) / 100))
      .replace(/([\d.]+)cqh/g, (_, size) => String((Number(size) * cell.height) / 100));
    const number = Number(filled);
    assert.ok(Number.isFinite(number), `the crop writes no number in "${atom}"`);
    if (pending === '*') value *= number;
    else if (pending === '/') value /= number;
    else value = number;
    pending = null;
  }
  assert.ok(pending === null, `the crop leaves "${expression}" open on an operator`);
  return value;
}

test('the box the stylesheet writes is the box the helper returns', () => {
  const crop = readFileSync(new URL('./art-cut.css', import.meta.url), 'utf8');
  const cellTerms = crop.match(/--art-card-k: min\(([^;]*)\);/);
  const containerTerms = crop.match(/--art-card-wide: min\(([\s\S]*?)\);/);
  assert.ok(cellTerms && containerTerms, 'each branch writes its card box as one min()');
  const boxOf = (terms, vars, cell) => Math.min(...terms.split(',').map((t) => cssMath(t, vars, cell)));
  // Every cell a cut tile is drawn in. `cell` is built from the aspect the helper
  // published, so the stylesheet and the helper are read the same box, not two.
  const cases = [
    ['a wide album window', ART_WINDOW_FAMILIES.swsh.rect, 'contain', ART_TILE_ASPECT_WIDE],
    ['the painting band', ART_WINDOW_FAMILIES.painting.rect, 'contain', ART_TILE_ASPECT_WIDE],
    ['a trimmed row thumb', ART_WINDOW_FAMILIES.wotc.rect, 'cover', ART_TILE_ASPECT_WIDE],
    ['a trimmed suggestion', ART_WINDOW_FAMILIES.sm.rect, 'cover', ART_TILE_ASPECT_WIDE],
    ['a full art in a wider cell', ART_FULL_ART_FAMILIES.illustration.rect, 'contain', ART_TILE_ASPECT_WIDE],
    ['a box of the picture\'s own shape', ART_FULL_ART_FAMILIES.trainer.rect, 'contain', 0],
  ];
  for (const [label, rectangle, fit, aspect] of cases) {
    const vars = artTileStyles(rectangle, { cellAspect: aspect, fit });
    const cell = { width: 308, height: 308 / vars['--art-cell-aspect'] };
    assertNear(
      artCardBox(rectangle, { cell, fit }).width,
      cell.width * boxOf(cellTerms[1], vars, cell),
      `${label}: the cell's own card box`,
      0.01,
    );
  }
  // The two-row cell is the one box the grid sizes, so its card box is spelled in
  // container units against the box a column of that width really hands it.
  const illustration = ART_FULL_ART_FAMILIES.illustration.rect;
  const tall = artTileStyles(illustration, { cellAspect: ART_TILE_ASPECT_TALL, fit: 'contain' });
  for (const column of [234, 308]) {
    const cell = gridBox(column, 2);
    assertNear(
      artCardBox(illustration, { cell, fit: 'contain' }).width,
      boxOf(containerTerms[1], tall, cell),
      `a two-row tile at a ${column}px column: the card box in container units`,
      0.01,
    );
  }
});

/** Every `{selector, body}` of `css` that paints `word` — a rule whose last selector
 * part carries it. At-rules are walked into, so a rule under `@media` or `@supports`
 * cannot hide from this file, and a tile that merely asks whether a figure layer is
 * in it is not a rule about that layer. */
function rulesPainting(css, word) {
  const source = css.replace(/\/\*[\s\S]*?\*\//g, '');
  const rules = [];
  let from = 0;
  for (let i = 0; i < source.length; i += 1) {
    if (source[i] !== '{') continue;
    let depth = 1;
    let end = i + 1;
    for (; end < source.length && depth > 0; end += 1) {
      if (source[end] === '{') depth += 1;
      else if (source[end] === '}') depth -= 1;
    }
    const body = source.slice(i + 1, end - 1);
    if (body.includes('{')) {
      from = i + 1;
      continue;
    }
    const selector = source.slice(from, i).trim();
    // What the rule paints: the last part of each complex selector, with any `:has()`
    // condition and any `:not()` exclusion taken off it.
    const subjects = selector
      .replace(/:(?:has|not|is|where|matches)\([^)]*\)/g, '')
      .split(',')
      .map((complex) => complex.trim().split(/[\s>+~]+/).filter(Boolean).pop() || '');
    if (subjects.some((subject) => subject.includes(word))) rules.push({ selector, body });
    from = end;
    i = end - 1;
  }
  return rules;
}

/** The declarations of a rule body that decide a box, not a paint. */
function boxDeclarations(body) {
  const decided = [
    'inset', 'position', 'left', 'right', 'top', 'bottom', 'width', 'height',
    'min-width', 'max-width', 'min-height', 'max-height', 'margin', 'aspect-ratio',
    'object-fit', 'object-position', 'object-view-box',
  ];
  return body
    .split(';')
    .map((line) => line.split(':')[0].trim().replace(/^-(?:webkit|moz)-/, ''))
    .filter((name) => decided.includes(name));
}

test('one rule boxes the scan and all three hover layers, from one card box', () => {
  const crop = readFileSync(new URL('./art-cut.css', import.meta.url), 'utf8');
  const market = readFileSync(new URL('./styles.css', import.meta.url), 'utf8');
  const landing = readFileSync(new URL('../../home/home.css', import.meta.url), 'utf8');
  const placement = crop.match(/([^\n}]*)\{\s*position: absolute;\s*width: calc\(100% \* var\(--art-card-k\)\)/);
  assert.ok(placement, 'the crop places every image of a cell at its card box');
  assert.equal(
    placement[1].trim(),
    'span.art-cut > img',
    'one rule reaches the scan and the three layers alike, on a tile as on a row',
  );
  // The box is written once, on the cell, from the region that cell shows and the cell's
  // own shape — the fit `--art-fit` draws that region at. Both placements read the same
  // numbers, so an edit to one of them cannot move the scan and leave a layer behind.
  const cardK = crop.match(/--art-card-k: min\(([^;]*)\);/);
  assert.ok(cardK, 'the cell defines its card box once, as the fit that shows the region');
  for (const read of ['--art-view-width', '--art-view-height', '--card-ratio', '--art-cell-aspect']) {
    assert.ok(cardK[1].includes(`var(${read})`), `the card box reads ${read}`);
  }
  const regionRead = (body) => ['left', 'top', 'width', 'height']
    .filter((part) => body.includes(`var(--art-view-${part})`));
  const placementBody = crop.slice(placement.index).match(/\{([^}]*)\}/)[1];
  // The two-row branch re-describes that box in container units and nothing else, so
  // a later change to the shape of the card cannot be made for one image only.
  const tall = crop.match(/:where\(\.tile-album\.tile-tall\) span\.art-cut > img/);
  assert.ok(tall, 'the two-row cell places the same images, not a subset of them');
  const tallBody = crop.slice(tall.index).match(/\{([^}]*)\}/)[1];
  assert.deepEqual(
    boxDeclarations(tallBody),
    ['width', 'left', 'top'],
    'the two-row branch re-describes the box and no other part of the placement',
  );
  assert.deepEqual(
    regionRead(tallBody),
    regionRead(placementBody),
    'both placements read the same region of the card',
  );
  const painted = rulesPainting(market, 'art-figure-layer');
  assert.ok(painted.length, 'the layers are styled somewhere, so the check below reads something');
  for (const layer of ['art-clean-base', 'art-figure-layer', 'art-figure-hover', 'art-figure-shadow']) {
    for (const [name, css] of [['art-cut.css', crop], ['styles.css', market], ['home.css', landing]]) {
      for (const rule of rulesPainting(css, layer)) {
        // Not in the idle phase, not in either hover phase, not on a narrow screen and
        // not with motion switched off: a box of its own moves a layer off the scan.
        assert.deepEqual(
          boxDeclarations(rule.body),
          [],
          `${name} boxes .${layer} as itself: ${rule.selector} sets ${boxDeclarations(rule.body).join(', ')}`,
        );
      }
    }
  }
});

/**
 * CSS specificity as `classes * 10 + elements`, which settles every tie this file
 * needs: no rule here carries an id. A functional pseudo weighs its argument, not
 * itself, and `:where()` weighs nothing — the only reason the two-row rule may be
 * quiet about the tile it places.
 */
function specificity(selector) {
  const flat = selector
    .replace(/:where\([^)]*\)/g, '')
    .replace(/:(?:not|is|has|matches)\(/g, '(');
  const classParts = flat.match(/\[[^\]]*\]|\.[A-Za-z][-\w]*|::?[A-Za-z][-\w]*/g) || [];
  const rest = flat.replace(/\[[^\]]*\]|\.[A-Za-z][-\w]*|::?[A-Za-z][-\w]*/g, ' ');
  const elements = rest.match(/(?:^|[\s>+~])(?:a|article|button|div|figure|img|input|p|section|span|ul)\b/g) || [];
  return classParts.length * 10 + elements.length;
}

test('the crop outranks the tile rules that box an image', () => {
  const crop = readFileSync(new URL('./art-cut.css', import.meta.url), 'utf8');
  const market = readFileSync(new URL('./styles.css', import.meta.url), 'utf8');
  const tile = readFileSync(new URL('../../solid/src/components/CardTile.jsx', import.meta.url), 'utf8');
  // What else a live tile hands an image: these size it to the tile — 100% wide, 63:88,
  // `object-fit: cover` — and they arrive after the crop, which styles.css imports at its
  // top. On a tie the tile wins, and a layer comes out the width of the cell while it is
  // still offset as if it were the card, which draws the figure up-left of it. Rules that
  // reach an image through `>` are not here: a cut cell's images are children of the
  // `.art-cut` span, which is the child of `.tile-art`, so a child rule cannot box one.
  const rivals = ['.tile img', '.tile-art img', '.hero-art img'];
  for (const selector of rivals) {
    assert.ok(
      market.includes(`${selector} {`) || market.includes(`${selector},`),
      `${selector} still boxes a tile image`,
    );
  }
  // Both halves of the crop: the card box every image is laid out at, and the region a
  // browser that can crop draws the picture into. Either one losing moves a layer, and
  // the second lost weight as soon as `.art-clean-base` joined the crop.
  const selectors = [
    crop.match(/^([^}\n]*)\{\s*position: absolute;/m)?.[1]?.trim(),
    crop.match(/^([^}\n]*)\{\s*inset: 0;/m)?.[1]?.trim(),
  ];
  for (const owned of selectors) {
    assert.ok(owned, 'the crop places its images somewhere');
    for (const selector of rivals) {
      assert.ok(
        specificity(owned) > specificity(selector),
        `${selector} (${specificity(selector)}) cannot outbox ${owned} (${specificity(owned)})`,
      );
    }
  }
  // The album's own shapes do box every image under `.tile-art`, heavily — and those are
  // exactly the two tiles that draw no crop, so no layer of theirs can be boxed at all.
  assert.match(
    tile,
    /cut=\{cut\(\) && !landscape\(\) && !item\(\)\}/,
    'the item and landscape tiles, which box their images to the tile, mount no cut cell',
  );
});

test('album card grid locks implicit row tracks to one 88x63 cell so piles cannot bloat shared rows', () => {
  const market = readFileSync(new URL('./styles.css', import.meta.url), 'utf8');
  assert.match(market, /\.card-select-host:has\(> \.grid\.album-grid\)\s*\{[^}]*display:\s*block[^}]*container-type:\s*inline-size/);
  assert.match(market, /\.card-select-host > \.grid\.album-grid\s*\{[^}]*grid-auto-rows:\s*calc\([^;]*63 \/ 88/);
  assert.match(market, /\.tile-pile-wrap\.tile-pile-tall\s*\{[^}]*min-height:\s*0/);
});
