/**
 * PA-C030 — the album tile draws the picture, not the card.
 *
 * One helper turns "a rectangle on this card" plus "the shape of this tile" into
 * the styles the tile needs: `artTileStyles(rectangle, shape)`, reached through
 * `artCutVars(card, surface, options)`. Every place that draws a card picture in
 * an album-sized cell calls it; no component or stylesheet copies the numbers.
 *
 * Where the rectangle comes from, in order:
 *   1. `artRect` on the card row — four whole numbers in thousandths of the card
 *      (x, y, w, h), used when present and sane. No catalog endpoint sends it
 *      yet, so today every tile falls through to 2 or 3.
 *   2. a set rule (`ART_SET_WINDOW_RULES`) — frames the era alone cannot tell
 *      apart: POP Series, the 2006–2007 EX batch.
 *   3. the era's frame family (`ART_ERA_WINDOW_FAMILIES`), `jp-promo` for a
 *      Japanese print no era matched, else `modern`.
 * The two-row cell asks the same questions of the full-art tables, so a painting
 * is cropped to the painting and never shows the card's chrome.
 *
 * `artFamiliesFor` reports which family was chosen and whether its numbers are
 * measured or provisional, which is what the /artwork/cuts sheet prints.
 */

import {
  ART_ERA_WINDOW_FAMILIES,
  ART_FULL_ART_DEFAULT_FAMILY,
  ART_FULL_ART_FAMILIES,
  ART_FULL_ART_RULES,
  ART_JAPANESE_WINDOW_FAMILY,
  ART_SET_WINDOW_RULES,
  ART_TILE_ASPECT_TALL,
  ART_TILE_ASPECT_WIDE,
  ART_WINDOW_FAMILIES,
} from './data/art-frame-families.js';
import { eraHaystack, matchTcgEra } from './tcg-eras.js';
import { tagTeamPartners } from './tag-team-partners.js';
import {
  isFeatureAlbumArt,
  isItemAlbumCard,
  isLandscapePrintName,
  resolveArtLayout,
} from './art-layout.js';

export { isFeatureAlbumArt, isItemAlbumCard, isLandscapePrintName, resolveArtLayout };
export { ART_TILE_ASPECT_TALL, ART_TILE_ASPECT_WIDE };

/** A card is 63mm × 88mm, so a scan is 63/88 wide: every fraction converts through this. */
export const ART_CUT_CARD_RATIO = 63 / 88;

/**
 * The modern framed window — under the name line, above the text box, inside the
 * border. Same numbers as the CSS `:root` fallback; the reference rectangle for a
 * card whose family is unknown.
 */
export const POKEMON_ART_CUT = {
  left: 0.086,
  top: 0.126,
  width: 0.828,
  height: 0.338,
  cardRatio: ART_CUT_CARD_RATIO,
};

/**
 * Full-art thumbnail (the `/artists` index covers, `/admin`, `/search` rows):
 * nearly the whole card, so a painting fills the one-row cell. Its shape in source
 * pixels is the cell's own (0.89 × 63/88 ÷ 0.456 ≈ 88/63), which is what lets
 * `contain` fill the cell without a band of shade.
 */
export const ART_CUT_BLEED_THUMB = {
  left: 0.055,
  top: 0.157,
  width: 0.89,
  height: 0.456,
  cardRatio: ART_CUT_CARD_RATIO,
};

/**
 * The `halfart` class (Sword & Shield Amazing Rare): the illustration box sits
 * above an attack sheet, so the band runs higher and shorter than a window. Same
 * numbers as the `amazing-rare` family.
 */
export const ART_CUT_HALFART = {
  left: 0.07,
  top: 0.102,
  width: 0.86,
  height: 0.358,
  cardRatio: ART_CUT_CARD_RATIO,
};

/**
 * Tile shapes. `cellAspect` is the box's width / height (0 = the box takes the
 * rectangle's own shape, so nothing crops and nothing letters); `fit` is how the
 * picture meets the box.
 */
const SHAPES = {
  album: { cellAspect: ART_TILE_ASPECT_WIDE, fit: 'contain' },
  thumb: { cellAspect: ART_TILE_ASPECT_WIDE, fit: 'contain' },
  auto: { cellAspect: 0, fit: 'cover' },
};

/** The two-row cell is the album's other shape. */
const TALL_SHAPE = { cellAspect: ART_TILE_ASPECT_TALL, fit: 'cover' };

/** Surfaces that draw a tile, each with the shape it draws. */
const SURFACE_SHAPES = {
  album: 'album',
  'artist-thumb': 'thumb',
  shop: 'auto',
  suggest: 'auto',
  zoom: 'auto',
};

/** A per-card rectangle must be at least 20% of the card wide and 10% high to draw. */
const MIN_ART_WIDTH = 0.2;
const MIN_ART_HEIGHT = 0.1;

function round(value) {
  return Math.round(value * 1e6) / 1e6;
}

/** A complete rectangle, in card fractions, with the scan ratio attached. */
function asRect(source) {
  return {
    left: Number(source.left),
    top: Number(source.top),
    width: Number(source.width),
    height: Number(source.height),
    cardRatio: ART_CUT_CARD_RATIO,
  };
}

/**
 * Parse a per-card rectangle: `"x y w h"`, `"x,y,w,h"` or `[x, y, w, h]` in whole
 * **thousandths of the card**. `null` when it is absent, malformed, reaches
 * outside the card or is too small to crop — a rejected rectangle falls back to
 * the family rather than failing, because the tile has to draw something either
 * way.
 */
export function parseArtRect(value) {
  if (value === null || value === undefined || value === '') return null;
  let parts;
  if (Array.isArray(value)) parts = value;
  else if (typeof value === 'string') parts = value.trim().split(/[\s,]+/);
  else return null;
  if (parts.length !== 4) return null;
  const thousandths = parts.map((part) => (typeof part === 'number' ? part : Number(String(part).trim())));
  if (thousandths.some((n) => !Number.isInteger(n) || n < 0 || n > 1000)) return null;
  const [x, y, w, h] = thousandths;
  if (w <= 0 || h <= 0 || x + w > 1000 || y + h > 1000) return null;
  if (w / 1000 < MIN_ART_WIDTH || h / 1000 < MIN_ART_HEIGHT) return null;
  return asRect({ left: x / 1000, top: y / 1000, width: w / 1000, height: h / 1000 });
}

/** Both spellings the catalog may use for the per-card rectangle. */
function artRectField(card) {
  return card?.artRect ?? card?.art_rect ?? null;
}

/** `${slug} ${set}`, compacted the way the era matcher compacts it. */
function setHay(card) {
  return eraHaystack(`${card?.slug || ''} ${card?.set || card?.set_name || card?.expansion_name || ''}`);
}

/** Name, set, number, rarity and class together: what a full-art family is read from. */
function classHay(card) {
  return eraHaystack([
    card?.name,
    card?.set || card?.set_name || card?.expansion_name,
    card?.number || card?.card_number || card?.expansion_number,
    card?.rarity,
    card?.tcgClass || card?.class || card?.rarity_kind,
  ].filter(Boolean).join(' '));
}

function printIsJapanese(card) {
  const nationality = String(card?.nationality || card?.nationality_name || '').toLowerCase();
  if (nationality) return nationality === 'japanese';
  return /(?:^|-)jpn?(?:-|_)|japanese|-jp-|(?:^|-)jp-/.test(String(card?.set || card?.set_name || card?.expansion_name || '').toLowerCase());
}

/** Trainer, item, stadium, supporter or energy: whichever field the row happens to carry. */
function isTrainerKind(card, layout) {
  if (layout === 'item') return true;
  const kind = String(card?.kind || card?.card_type || card?.supertype || card?.type || '').toLowerCase();
  if (kind && kind !== 'pokémon' && kind !== 'pokemon') return true;
  return Boolean(String(card?.trainerName || card?.trainer_name || '').trim());
}

/**
 * The full-art families the rule list cannot read off a pattern. Each gets the
 * card, its compacted name and its compacted class text.
 */
const FULL_ART_TESTS = {
  tagTeam: (card, nameHay) => Boolean(tagTeamPartners(card?.name))
    || /tag.?team/.test(String(card?.name || ''))
    || /tag-team/.test(nameHay),
  vFamily: (card, nameHay) => /(?:^|-)(?:v|vmax|vstar|v-union)(?:-|$)/.test(nameHay),
  exModern: (card, nameHay, classHayText, era) => /(?:^|-)ex(?:-|$)/.test(nameHay)
    && (era === 'Scarlet & Violet' || era === 'Mega Evolution'),
  gxOrEx: (card, nameHay) => /(?:^|-)(?:gx|ex)(?:-|$)/.test(nameHay),
};

/**
 * Which families a card's picture belongs to, and where the numbers came from:
 * `{ window, fullArt, layout, era, source }`. `fullArt` is `null` for a card with
 * no painting; `source` is `'card'` when the row's own `artRect` is sane enough
 * to decide the rectangle. Components do not branch on this — `artRectFor` does.
 */
export function artFamiliesFor(card) {
  const hay = setHay(card);
  const era = matchTcgEra(hay) || '';
  const layout = resolveArtLayout(card);
  const nameHay = eraHaystack(card?.name);
  const allHay = classHay(card);

  let window = ART_ERA_WINDOW_FAMILIES[era] || 'modern';
  if (!era && printIsJapanese(card)) window = ART_JAPANESE_WINDOW_FAMILY;
  for (const rule of ART_SET_WINDOW_RULES) {
    if (rule.test.test(hay)) {
      window = rule.family;
      break;
    }
  }
  if (layout === 'halfart') window = 'amazing-rare';

  let fullArt = null;
  if (layout === 'bleed' || layout === 'item') {
    for (const rule of ART_FULL_ART_RULES) {
      const hit
        = (rule.kind === 'trainer' && isTrainerKind(card, layout))
        || (rule.nameTest && FULL_ART_TESTS[rule.nameTest]?.(card, nameHay, allHay, era))
        || (rule.test && rule.test.test(allHay));
      if (hit) {
        fullArt = rule.family;
        break;
      }
    }
    if (!ART_FULL_ART_FAMILIES[fullArt]) fullArt = ART_FULL_ART_DEFAULT_FAMILY;
  }

  return {
    window,
    fullArt,
    layout,
    era,
    source: parseArtRect(artRectField(card)) ? 'card' : 'family',
  };
}

/**
 * The rectangle for a card, with everything a tile or a report needs about it:
 * `{ rect, visible, cellAspect, fit, family, status, source, note, tall }`.
 *
 * `rect` is the family's (or the row's) rectangle; `visible` is the part of it the
 * tile shows — all of it under `contain`, the centred aspect-matched part under
 * `cover`. `status` is `'card'`, `'measured'` or `'provisional'`.
 *
 * Options: `surface` picks the tile's shape, `tall` asks the two-row cell (a
 * full art on the album is tall by itself), `fit` and `cellAspect` override,
 * `shape` names the shape directly.
 */
export function artRectFor(card, options = {}) {
  const shapeName = options.shape || SURFACE_SHAPES[options.surface] || 'album';
  const base = SHAPES[shapeName] || SHAPES.album;
  const families = artFamiliesFor(card);
  const own = parseArtRect(artRectField(card));
  const feature = families.layout === 'bleed' || families.layout === 'item';
  const tall = options.tall === undefined
    ? shapeName === 'album' && feature && families.layout !== 'landscape'
    : Boolean(options.tall);

  const table = tall && families.fullArt ? ART_FULL_ART_FAMILIES : ART_WINDOW_FAMILIES;
  const familyId = tall && families.fullArt ? families.fullArt : families.window;
  const family = table[familyId]
    || table[tall ? ART_FULL_ART_DEFAULT_FAMILY : 'modern']
    || { rect: POKEMON_ART_CUT, status: 'measured', note: 'reference window' };

  // A card with a painting has no illustration window to crop, so any tile that
  // is not the album's one-row cell shows the painting itself. The thumbnail
  // rectangle is measured for that: its shape is the one-row cell's, and an
  // `auto` surface takes it from the rectangle instead.
  const painting = feature && !(tall && families.fullArt) ? ART_CUT_BLEED_THUMB : null;
  const rect = own || painting || asRect(family.rect);

  const shape = tall ? TALL_SHAPE : base;
  const cellAspect = Number(options.cellAspect) || shape.cellAspect;
  const fit = options.fit || (cellAspect ? shape.fit : 'cover');

  return {
    rect,
    visible: visibleArtRect(rect, cellAspect, fit),
    cellAspect,
    fit,
    family: painting ? 'painting' : familyId,
    fullArt: families.fullArt,
    window: families.window,
    layout: families.layout,
    era: families.era,
    status: own ? 'card' : (painting ? 'measured' : family.status || 'provisional'),
    source: own ? 'card' : 'family',
    note: own
      ? 'rectangle from the card row'
      : (painting ? 'the painting band every non-album tile uses' : family.note || ''),
    tall,
    shape: cellAspect ? shapeName : 'auto',
  };
}

/** A rectangle's shape in source pixels, which is what a tile crops against. */
export function artRectAspect(rectangle) {
  return (rectangle.width * ART_CUT_CARD_RATIO) / rectangle.height;
}

/**
 * The part of `rect` a cell of `cellAspect` (width / height) shows.
 *
 * `contain` shows the whole rectangle. `cover` fills the cell, so the cell trims
 * the rectangle's long side, centred, and never widens beyond the rectangle. The
 * result has the cell's own shape, which is what lets the legacy crop (negative
 * offsets, no `object-view-box`) land the same region the modern crop does.
 */
export function visibleArtRect(rectangle, cellAspect, fit = 'cover') {
  const source = asRect(rectangle);
  if (fit !== 'cover' || !cellAspect) return source;
  if (artRectAspect(source) > cellAspect) {
    const width = Math.min(source.width, (source.height * cellAspect) / ART_CUT_CARD_RATIO);
    return { ...source, left: round(source.left + (source.width - width) / 2), width: round(width) };
  }
  const height = Math.min(source.height, (source.width * ART_CUT_CARD_RATIO) / cellAspect);
  return { ...source, top: round(source.top + (source.height - height) / 2), height: round(height) };
}

/**
 * The one drawing helper: a rectangle on the card in, the styles a tile needs out.
 *
 * `--art-*` is the rectangle; `--art-view-*` is the region the cell shows. The
 * modern crop passes `--art-view-*` to `object-view-box` with `--art-fit` and
 * `--art-position`; the legacy crop places the image from `--art-view-*` and
 * `--art-cell-aspect`. Both read the same numbers, so both crop the same picture.
 *
 * Shape options: `cellAspect` (0 lets the box take the rectangle's shape), `fit`,
 * `position`.
 */
export function artTileStyles(rectangle, options = {}) {
  const source = asRect(rectangle);
  const cellAspect = options.cellAspect === undefined ? ART_TILE_ASPECT_WIDE : Number(options.cellAspect);
  const fit = options.fit === 'contain' ? 'contain' : 'cover';
  const view = visibleArtRect(source, cellAspect, fit);
  const styles = {
    '--art-left': round(source.left),
    '--art-top': round(source.top),
    '--art-width': round(source.width),
    '--art-height': round(source.height),
    '--art-view-left': round(view.left),
    '--art-view-top': round(view.top),
    '--art-view-width': round(view.width),
    '--art-view-height': round(view.height),
    '--art-fit': fit,
    '--art-position': options.position || 'center',
    '--card-ratio': round(ART_CUT_CARD_RATIO),
  };
  if (cellAspect) styles['--art-cell-aspect'] = round(cellAspect);
  else {
    // An `auto` tile is the rectangle's own shape: the box takes it, and the
    // placement maths below still has a cell aspect to work from.
    styles['--art-cell-aspect'] = round((source.width * ART_CUT_CARD_RATIO) / source.height);
    styles['aspect-ratio'] = `${round(source.width * ART_CUT_CARD_RATIO)} / ${round(source.height)}`;
  }
  return styles;
}

/**
 * The image side of the same crop, for a component that paints its own box
 * instead of the shared `.art-cut` rules (the careers shots). Numbers, not custom
 * properties: the box is placed so the visible region covers it with its centre at
 * the centre, exactly as the stylesheet does.
 */
export function artTileImageStyles(rectangle, options = {}) {
  const source = asRect(rectangle);
  const cellAspect = options.cellAspect === undefined
    ? ART_TILE_ASPECT_WIDE
    : (Number(options.cellAspect) || artRectAspect(source));
  const fit = options.fit === 'contain' ? 'contain' : 'cover';
  const view = visibleArtRect(source, cellAspect, fit);
  return {
    position: 'absolute',
    display: 'block',
    width: `${round(100 / view.width)}%`,
    height: 'auto',
    'max-width': 'none',
    'aspect-ratio': `${round(ART_CUT_CARD_RATIO)}`,
    'object-fit': 'fill',
    left: `${round((-100 * view.left) / view.width)}%`,
    top: `${round(50 - (100 * (view.top + view.height / 2) * cellAspect) / (view.width * ART_CUT_CARD_RATIO))}%`,
  };
}

/**
 * `{left, top, width, height, cardRatio}` — the rectangle a tile crops to, in the
 * shape `CardArt` already hands to `figureOrigin`. `surface` picks the tile's
 * shape; `tall` forces the two-row cell.
 */
export function artCutFor(card, surface = 'album', options = {}) {
  return artRectFor(card, { ...options, surface }).rect;
}

/**
 * The inline style a tile needs, for `card` on `surface`. Components call this and
 * nothing else about the crop.
 */
export function artCutVars(card, surface = 'album', options = {}) {
  const cut = artRectFor(card, { ...options, surface });
  return artTileStyles(cut.rect, { cellAspect: cut.cellAspect, fit: cut.fit, position: options.position });
}

/**
 * How a tile should draw its picture — the layout class, whether it rotates
 * instead of cropping, whether it takes the two-row cell, and the families behind
 * the numbers. Kept here so the album, the pile, the desk and the sheet agree.
 */
export function artTileShape(card, surface = 'album') {
  const landscape = isLandscapePrintName(card?.name);
  return {
    ...artFamiliesFor(card),
    landscape,
    tall: !landscape && isFeatureAlbumArt(card),
    cut: !landscape && !isItemAlbumCard(card),
    item: isItemAlbumCard(card),
    surface,
  };
}

/**
 * The same geometry in pixels, for the contact sheet's swatch and for tests that
 * want numbers rather than custom properties. `cellWidth` is the tile's CSS
 * width; `image` and `offset` are the box the tile would place.
 */
export function artCutPixels(card, options = {}) {
  const cellWidth = Number(options.cellWidth) || 88;
  const cut = artRectFor(card, options);
  const aspect = cut.cellAspect || artRectAspect(cut.visible);
  const imageWidth = cellWidth / cut.visible.width;
  return {
    cell: { width: round(cellWidth), height: round(cellWidth / aspect) },
    image: { width: round(imageWidth), height: round(imageWidth / ART_CUT_CARD_RATIO) },
    offset: {
      left: round(-cut.visible.left * imageWidth),
      top: round(-cut.visible.top * imageWidth / ART_CUT_CARD_RATIO),
    },
    rect: cut.rect,
    visible: cut.visible,
    family: cut.family,
    window: cut.window,
    fullArt: cut.fullArt,
    layout: cut.layout,
    era: cut.era,
    status: cut.status,
    source: cut.source,
    note: cut.note,
    fit: cut.fit,
    tall: cut.tall,
  };
}

/** The family tables, so the sheet and the docs can list what is measured and what is not. */
export function artFamilyTables() {
  return {
    window: ART_WINDOW_FAMILIES,
    fullArt: ART_FULL_ART_FAMILIES,
    eraFamilies: ART_ERA_WINDOW_FAMILIES,
    setRules: ART_SET_WINDOW_RULES,
    japaneseWindowFamily: ART_JAPANESE_WINDOW_FAMILY,
    tallAspect: ART_TILE_ASPECT_TALL,
    wideAspect: ART_TILE_ASPECT_WIDE,
  };
}
