import assert from 'node:assert/strict';
import test from 'node:test';
import {
  ART_CUT_CARD_RATIO,
  ART_TILE_ASPECT_TALL,
  ART_TILE_ASPECT_WIDE,
  artCutFor,
  artCutVars,
  artFamiliesFor,
  artRectAspect,
  artRectFor,
  artTileImageStyles,
  artTileShape,
  artTileStyles,
  isLandscapePrintName,
  parseArtRect,
  visibleArtRect,
} from './art-cut.js';
import {
  ART_FULL_ART_FAMILIES,
  ART_WINDOW_FAMILIES,
} from './data/art-frame-families.js';
import { TCG_ERA_CATALOG, TCG_ERA_ORDER } from './tcg-eras.js';

const RECT_KEYS = ['left', 'top', 'width', 'height'];

/** art-cut.js's measured painting band, spelled out so a change here is a decision. */
const PAINTING_BAND = { left: 0.055, top: 0.157, width: 0.89, height: 0.456 };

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

test('a two-row cell trims every full-art family to its own shape, centred', () => {
  for (const [id, row] of Object.entries(ART_FULL_ART_FAMILIES)) {
    const view = visibleArtRect(row.rect, ART_TILE_ASPECT_TALL, 'cover');
    // Inside the rectangle, and never wider or taller than it.
    assert.ok(view.left >= row.rect.left - 1e-6, `${id} reaches left of the rectangle`);
    assert.ok(view.top >= row.rect.top - 1e-6, `${id} reaches above the rectangle`);
    assert.ok(view.left + view.width <= row.rect.left + row.rect.width + 1e-6, `${id} overflows right`);
    assert.ok(view.top + view.height <= row.rect.top + row.rect.height + 1e-6, `${id} overflows below`);
    assert.ok(view.width <= row.rect.width + 1e-6, `${id} widens beyond the rectangle`);
    assert.ok(view.height <= row.rect.height + 1e-6, `${id} lengthens beyond the rectangle`);
    // The trimmed region is the cell's shape, and it is the rectangle's centre.
    assertNear(artRectAspect(view), ART_TILE_ASPECT_TALL, `${id} visible aspect`, 1e-5);
    assertNear(view.left + view.width / 2, row.rect.left + row.rect.width / 2, `${id} centre x`, 1e-6);
    assertNear(view.top + view.height / 2, row.rect.top + row.rect.height / 2, `${id} centre y`, 1e-6);
  }
});

test('no full-art family draws the name plate or the footer band', () => {
  // The tables sit on the rule on purpose, so the comparison carries a rounding lead.
  const FOOTER = 0.7 + 1e-9;
  for (const [id, row] of Object.entries(ART_FULL_ART_FAMILIES)) {
    assert.ok(row.rect.top >= 0.1 - 1e-9, `${id} starts above the name and HP line`);
    assert.ok(row.rect.top + row.rect.height <= FOOTER, `${id} reaches into the attack and footer text`);
  }
});

/**
 * The legacy branch of styles.css has no `object-view-box`: it places an oversized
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
  for (const [id, row] of Object.entries(ART_FULL_ART_FAMILIES)) {
    const box = placedCell(row.rect, { cellAspect: ART_TILE_ASPECT_TALL, fit: 'cover', cellWidth: 88 });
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
      `${id} fit centre y`,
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
  ];
  for (const value of rejected) {
    assert.equal(parseArtRect(value), null, `${JSON.stringify(value)} must not be drawn`);
  }
  // The edges of the allowed box: the whole width, the minimum height.
  assertRectNear(parseArtRect('0 0 1000 100'), rect(0, 0, 1, 0.1), 'minimum height');
  assert.equal(parseArtRect('0 0 1000 90'), null, 'below the minimum height');
  assert.equal(parseArtRect('0 0 190 500'), null, 'below the minimum width');

  const card = windowCard({ set: 'Base Set', name: 'Alakazam', artRect: '0 0 150 900' });
  const cut = artRectFor(card, { surface: 'album' });
  assert.equal(cut.source, 'family');
  assert.equal(cut.family, 'wotc');
  assertRectNear(cut.rect, ART_WINDOW_FAMILIES.wotc.rect, 'fallback rectangle');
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
  assert.equal(cut.fit, 'cover');
  assertRectNear(cut.rect, ART_FULL_ART_FAMILIES['tag-team'].rect, 'tag team rectangle');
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
    const shape = artTileShape(card, 'album');
    assert.equal(shape.tall, true, `${card.name} takes the two-row cell`);
    assert.equal(shape.fullArt, family, `${card.name} full-art family`);
    const cut = artRectFor(card, { surface: 'album' });
    assertRectNear(cut.rect, ART_FULL_ART_FAMILIES[family].rect, `${card.name} rectangle`);
  }
});

test('a trainer painting is cropped away from its name bar and rules box', () => {
  const card = { name: 'Faba', set: 'Ultra Prism', number: 'Ultra Rare | 154/156', kind: 'trainer' };
  const families = artFamiliesFor(card);
  assert.equal(families.fullArt, 'trainer');
  const cut = artRectFor(card, { surface: 'album' });
  assertRectNear(cut.rect, ART_FULL_ART_FAMILIES.trainer.rect, 'trainer rectangle');
});

test('a Japanese print no era matched wears the promo frame', () => {
  const promo = windowCard({ set: 'S-P Promos', number: '061/S-P', nationality: 'Japanese' });
  assert.equal(artFamiliesFor(promo).era, '');
  assert.equal(artFamiliesFor(promo).window, 'jp-promo');
  const deckKit = windowCard({ set: 'Deck Kit 1', number: '1', nationality: 'Japanese' });
  assert.equal(artFamiliesFor(deckKit).window, 'jp-promo');
  // A Japanese print whose era does match keeps that era's measured frame.
  const mep = windowCard({ set: 'M-P Promos', number: '125/M-P', nationality: 'Japanese' });
  assert.equal(artFamiliesFor(mep).era, 'Mega Evolution');
  assert.equal(artFamiliesFor(mep).window, 'sv');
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
  const shape = artTileShape({ name, set: 'Majestic Dawn', number: '90/106' }, 'album');
  assert.equal(shape.landscape, true);
  assert.equal(shape.tall, false);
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
    if (!families.era) unmatched.push(name);
    if (families.era) {
      assert.ok(TCG_ERA_ORDER.includes(families.era), `${name} → ${families.era} is not an era`);
    }
  }
  assert.deepEqual(unmatched, [], 'every set name in the catalog carries an era');
});

test('a painting band is what every non-album tile of a painting draws', () => {
  const bleed = { name: 'Victini V', set: 'Battle Styles', number: 'Ultra Rare | 144/163' };
  for (const surface of ['shop', 'suggest', 'zoom', 'artist-thumb']) {
    const cut = artRectFor(bleed, { surface });
    assertRectNear(cut.rect, PAINTING_BAND, `${surface} band`);
    assert.equal(cut.family, 'painting', `${surface} says where its numbers came from`);
    assert.equal(cut.tall, false, `${surface} has no two-row cell`);
    assert.equal(cut.status, 'measured', `${surface} band is measured`);
  }
  // Only the album's own cell asks the rectangle, and it is the painting family.
  const album = artRectFor(bleed, { surface: 'album' });
  assert.equal(album.family, 'v-vmax');
  assertRectNear(album.rect, ART_FULL_ART_FAMILIES['v-vmax'].rect, 'album painting');
  assert.equal(album.cellAspect, ART_TILE_ASPECT_TALL);
  // A framed card keeps its window family on every surface.
  const framed = artRectFor(windowCard({ set: 'Base Set', name: 'Alakazam' }), { surface: 'shop' });
  assertRectNear(framed.rect, ART_WINDOW_FAMILIES.wotc.rect, 'shop window');
  assert.equal(framed.family, 'wotc');
  // An `auto` box has no cell aspect of its own: the rectangle sets the box.
  assert.equal(framed.cellAspect, 0);
  assert.equal(framed.fit, 'cover');
});

test('the album window tile never gets a cover band, and the thumb keeps contain (D000051)', () => {
  const framed = windowCard({ set: 'Base Set', name: 'Alakazam', number: '55574' });
  const cut = artRectFor(framed, { surface: 'album' });
  assert.equal(cut.fit, 'contain');
  assertRectNear(cut.visible, cut.rect, 'window shows the whole rectangle');
  assertRectNear(artCutFor(framed, 'album'), ART_WINDOW_FAMILIES.wotc.rect, 'album window cut');
});
