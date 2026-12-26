/**
 * The album tile draws the picture, not the card.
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
 *      apart: POP Series, the 2006–2007 EX batch. A rule only counts once its family
 *      is `measured`: while it is an estimate the title keeps drawing the era's
 *      measured frame, and the report names both rows.
 *   3. the era's frame family (`ART_ERA_WINDOW_FAMILIES`), `jp-promo` for a
 *      Japanese print no era matched, else the `modern` reference window.
 * The two-row cell asks the same questions of the full-art tables, so a painting
 * is cropped to the painting and never shows the card's chrome.
 *
 * `status` says what the numbers are worth: `card` (the row's own rectangle),
 * `measured` (a measured frame, or the reference window on a card whose era was
 * recognized), `fallback` (a print no era matched, drawn with the reference
 * window), `provisional` (an estimate that still waits for a measurement).
 *
 * `artFamiliesFor` reports which family was chosen and whether its numbers are
 * measured or provisional, which is what the /artwork/cuts sheet prints.
 */

import {
  ART_ERA_WINDOW_FAMILIES,
  ART_CONTENT_MAX,
  ART_FULL_ART_DEFAULT_FAMILY,
  ART_FULL_ART_FAMILIES,
  ART_FULL_ART_RULES,
  ART_JAPANESE_WINDOW_FAMILY,
  ART_LAST_RESORT_WINDOW_FAMILY,
  ART_RECT_MODERN,
  ART_RECT_PAINTING,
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
export { ART_RECT_MODERN, ART_RECT_PAINTING, ART_TILE_ASPECT_TALL, ART_TILE_ASPECT_WIDE };

/** A card is 63mm × 88mm, so a scan is 63/88 wide: every fraction converts through this. */
export const ART_CUT_CARD_RATIO = 63 / 88;

/**
 * The modern framed window — under the name line, above the text box, inside the
 * border. The `modern` family row is the same measurement; this is its shape as a
 * rectangle, for markup the helper never reached.
 */
export const POKEMON_ART_CUT = { ...ART_RECT_MODERN, cardRatio: ART_CUT_CARD_RATIO };

/**
 * Full-art thumbnail (the `/artists` index covers, `/admin`, `/search` rows):
 * nearly the whole card, so a painting fills the one-row cell. Its shape in source
 * pixels is the cell's own (88∶63), which is what lets `contain` fill the cell
 * without a band of shade. `art-cut.js` reads it from the `painting` row of
 * `ART_WINDOW_FAMILIES`, so the table and this constant cannot drift.
 */
export const ART_CUT_BLEED_THUMB = { ...ART_RECT_PAINTING, cardRatio: ART_CUT_CARD_RATIO };


/**
 * Tile shapes. `cellAspect` is the box's width / height (0 = the box takes the
 * rectangle's own shape, so nothing crops and nothing letters); `fit` is how the
 * picture meets the box. Every box here is one number the CSS reads back from
 * `--art-cell-aspect`, so a tile's shape is written once.
 */
const SHAPES = {
  album: { cellAspect: ART_TILE_ASPECT_WIDE, fit: 'contain' },
  thumb: { cellAspect: ART_TILE_ASPECT_WIDE, fit: 'contain' },
  /* The desk's row thumbs and the suggestion thumb are fixed boxes: one shape for
   * every card, so a list never changes its row heights by family. */
  shop: { cellAspect: ART_TILE_ASPECT_WIDE, fit: 'cover' },
  suggest: { cellAspect: ART_TILE_ASPECT_WIDE, fit: 'cover' },
  auto: { cellAspect: 0, fit: 'cover' },
};

/**
 * The two-row cell's reference shape: one column of the album grid over two rows.
 * The grid adds a row gap, so the box a tile really gets is a little narrower than
 * this — which is why the tall crop is `contain` (the whole rectangle always shows)
 * and why its placement in `styles.css` reads the box, not this number.
 */
const TALL_SHAPE = { cellAspect: ART_TILE_ASPECT_TALL, fit: 'contain' };

/** Surfaces that draw a tile, each with the shape it draws. */
const SURFACE_SHAPES = {
  album: 'album',
  'artist-thumb': 'thumb',
  shop: 'shop',
  suggest: 'suggest',
};

/** A per-card rectangle must be at least 20% of the card wide and 10% high to draw. */
const MIN_ART_WIDTH = 0.2;
const MIN_ART_HEIGHT = 0.1;

/**
 * … and it must be a picture, not the card: `ART_CONTENT_MAX` wide is a whole
 * scan, and a rectangle that low runs into the rules text and the footer. The
 * bottom bound is looser than the family tables' because a per-card rectangle is
 * measured on one scan, not fitted to a tile.
 */
const MIN_ART_TOP = 0.05;
const MAX_ART_BOTTOM = 0.8;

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
 * outside the card, is too small to crop or is not a picture — a rejected
 * rectangle falls back to the family rather than failing, because the tile has to
 * draw something either way.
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
  if (w / 1000 >= ART_CONTENT_MAX) return null;
  if (y / 1000 < MIN_ART_TOP || (y + h) / 1000 > MAX_ART_BOTTOM) return null;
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

/**
 * A card the row says is a trainer. The only field any catalog here carries for the
 * class is `supertype` ("Trainer" / "Pokémon", the spelling in
 * `market/src/data/limitless.json`), so that is what is read. An energy, tool,
 * stadium or item tile is `layout === 'item'`, which the layout rules decide from
 * the card's own name and number.
 *
 * `card_type` is a catalog row type ("Trading card" on every card of a Pokémon
 * artist's rows) and `kind` is a product kind; a filled trainer credit is neither a
 * class nor a name — none of them says what the card is, so none chooses a rectangle.
 */
const TRAINER_CLASS = /\b(?:trainer|supporter|stadium|item|tool)\b/;

function isTrainerKind(card, layout) {
  if (layout === 'item') return true;
  return TRAINER_CLASS.test(String(card?.supertype || '').trim().toLowerCase());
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

/** A row whose numbers came off a scan. */
function isMeasured(row) {
  return row?.status === 'measured';
}

/**
 * The row whose numbers a tile may draw. An estimate that has never been measured
 * borrows the numbers of the measured row it was carried from, so a frame that
 * already fits never moves on the strength of an estimate; the borrower is still
 * reported as provisional, because a borrowed rectangle is an approximation.
 * `{ id, row, borrowed }`.
 */
export function drawnFamily(id, table) {
  const chosen = table[id] || table[ART_LAST_RESORT_WINDOW_FAMILY] || FALLBACK_FAMILY;
  if (isMeasured(chosen) || !chosen.inherits) return { id, row: chosen, borrowed: false };
  const row = table[chosen.inherits] || chosen;
  return { id: chosen.inherits, row, borrowed: true };
}

/**
 * Which families a card's picture belongs to, and where the numbers came from:
 * `{ window, fullArt, layout, era, artRect, source }`. `fullArt` is `null` for a
 * card with no painting; `artRect` is the row's own rectangle when it is sane
 * enough to decide one, and `source` says so. Which row's numbers the chosen family
 * draws is `drawnFamily`. Components do not branch on this — `artRectFor` does.
 */
export function artFamiliesFor(card) {
  const hay = setHay(card);
  const era = matchTcgEra(hay) || '';
  const layout = resolveArtLayout(card);
  // The row this card's era alone would pick. A set rule may name a more precise row,
  // but while that row is an estimate the era's measured frame is what the title drew
  // before the rule existed, so it is what the title keeps drawing.
  const eraWindow = ART_ERA_WINDOW_FAMILIES[era];
  let windowFrom = eraWindow ? 'era' : '';
  const nameHay = eraHaystack(card?.name);
  const allHay = classHay(card);
  const artRect = parseArtRect(artRectField(card));

  let window = ART_ERA_WINDOW_FAMILIES[era] || ART_LAST_RESORT_WINDOW_FAMILY;
  // A Japanese print whose era carries no window row of its own is a promo: the promo
  // estimate, not the last-resort band.
  if (printIsJapanese(card) && !ART_ERA_WINDOW_FAMILIES[era]) { window = ART_JAPANESE_WINDOW_FAMILY; windowFrom = 'print'; }
  for (const rule of ART_SET_WINDOW_RULES) {
    if (rule.test.test(hay)) {
      window = rule.family;
      windowFrom = 'set';
      break;
    }
  }
  if (layout === 'halfart') { window = 'amazing-rare'; windowFrom = 'layout'; }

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
    windowFrom,
    eraWindow,
    fullArt,
    layout,
    era,
    artRect,
    source: artRect ? 'card' : 'family',
  };
}

/** Only reachable when a table loses the row it is asked for. */
const FALLBACK_FAMILY = {
  rect: ART_RECT_MODERN,
  status: 'fallback',
  note: 'reference window: no family row matched at all',
};

/**
 * The rectangle for a card, with everything a tile or a report needs about it:
 * `{ rect, visible, cellAspect, fit, family, status, source, note, tall }`.
 *
 * `rect` is the family's (or the row's) rectangle; `visible` is the part of it the
 * tile shows — all of it under `contain`, the centred aspect-matched part under
 * `cover`. `status` is `'card'`, `'measured'`, `'fallback'` or `'provisional'`, and
 * `family` names the row `rect` came from.
 *
 * Options: `surface` picks the tile's shape, `tall` asks the two-row cell (a full
 * art on the album is tall by itself), `fit` and `cellAspect` override, `shape`
 * names the shape directly.
 */
export function artRectFor(card, options = {}) {
  const shapeName = options.shape || SURFACE_SHAPES[options.surface] || 'album';
  const base = SHAPES[shapeName] || SHAPES.album;
  const families = artFamiliesFor(card);
  const feature = families.layout === 'bleed' || families.layout === 'item';
  const tall = options.tall === undefined
    ? shapeName === 'album' && feature && families.layout !== 'landscape'
    : Boolean(options.tall);
  const shape = tall ? TALL_SHAPE : base;
  const cellAspect = Number(options.cellAspect) || shape.cellAspect;
  const fit = options.fit || (cellAspect ? shape.fit : 'cover');

  const table = tall && families.fullArt ? ART_FULL_ART_FAMILIES : ART_WINDOW_FAMILIES;
  const chosen = tall && families.fullArt ? families.fullArt : families.window;
  const drawn = drawnFamily(chosen, table);

  // A row's own rectangle is only drawn when this cell can show it whole: a
  // `contain` cell narrower than the rectangle crops in one browser and bands in
  // the other, which is the disagreement the helper exists to remove.
  const own = families.artRect
    && (fit !== 'contain' || !cellAspect || artRectAspect(families.artRect) >= cellAspect)
    ? families.artRect
    : null;

  // An estimate never displaces a measurement: a set rule naming a row nobody has
  // measured yet keeps drawing the era's measured frame, which is what the title drew
  // before the row existed. The row the rule named is still reported, so its own
  // numbers can be measured per set later. A row named on purpose by a layout (the
  // half-art override) or a Japanese print keeps its estimate: no era measured it.
  const eraDrawn = table === ART_WINDOW_FAMILIES
    && families.windowFrom === 'set'
    && !isMeasured(table[chosen])
    && families.eraWindow
    ? drawnFamily(families.eraWindow, table)
    : null;
  const keepEra = eraDrawn && isMeasured(eraDrawn.row) && eraDrawn.row !== drawn.row;
  // A card with a painting has no illustration window to crop, so any tile that is
  // not the album's two-row cell draws the painting band: the `painting` row of the
  // window table, whose shape is the one-row cell's.
  const painting = feature && !(tall && families.fullArt) ? ART_WINDOW_FAMILIES.painting : null;
  const row = painting || (keepEra ? eraDrawn.row : drawn.row);
  const frameId = painting ? 'painting' : (keepEra ? eraDrawn.id : drawn.id);
  const rect = own || asRect(row.rect);
  const lastResort = !painting && !drawn.borrowed
    && drawn.id === ART_LAST_RESORT_WINDOW_FAMILY && !families.era;

  return {
    rect,
    visible: visibleArtRect(rect, cellAspect, fit),
    cellAspect,
    fit,
    family: frameId,
    fullArt: families.fullArt,
    window: families.window,
    layout: families.layout,
    era: families.era,
    status: own
      ? 'card'
      : (lastResort ? 'fallback'
        : (keepEra || drawn.borrowed || !isMeasured(row) ? 'provisional' : row.status)),
    source: own ? 'card' : 'family',
    note: own
      ? 'rectangle from the card row'
      : (keepEra
        ? `${row.note} Draws the measured ${eraDrawn.id} frame: ${chosen} is not measured yet.`
        : (drawn.borrowed
          ? `${row.note} Borrows the ${drawn.id} numbers: ${chosen} is not measured yet.`
          : (row.note || ''))),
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
 * The cell's one card box: where the whole card sits inside a tile, in that tile's
 * own pixels. `art-cut.css` draws it as `--art-card-k` (and as `--art-card-wide`,
 * the same number in container units, in the album's two-row cell) and gives it to
 * every image in the cell — the scan and the three hover layers alike — so a figure
 * lifted out of a crop lands on its own place in the picture.
 *
 * The card is the largest one whose region still fits inside the cell whole, and
 * taller by `ART_CUT_CARD_RATIO`, with that region's centre at the cell's centre:
 * whichever side of the cell runs out first sets it, and a region trimmed to the
 * cell's shape runs out on both sides at once. Pass `cell` ({width, height}) for a box
 * the grid sized rather than the helper — the album's two-row tile — `cellWidth` for
 * one the caller only knows sideways, and the region is trimmed to `cellAspect`, which
 * the cell's own shape answers for.
 *
 * Returns `{left, top, width, height}` plus the `view` it was placed from and the
 * `cell` it was placed in.
 */
export function artCardBox(rectangle, options = {}) {
  const source = asRect(rectangle);
  const fit = options.fit === 'contain' ? 'contain' : 'cover';
  const widthOf = Number(options.cellWidth) || 100;
  const cell = options.cell
    ? { width: Number(options.cell.width), height: Number(options.cell.height) }
    : {
      width: widthOf,
      height: widthOf / (options.cellAspect || ART_TILE_ASPECT_WIDE),
    };
  const view = visibleArtRect(
    source,
    options.cellAspect === undefined ? cell.width / cell.height : Number(options.cellAspect),
    fit,
  );
  const cardWidth = Math.min(
    cell.width / view.width,
    (cell.height * ART_CUT_CARD_RATIO) / view.height,
  );
  const cardHeight = cardWidth / ART_CUT_CARD_RATIO;
  return {
    left: round(cell.width / 2 - (view.left + view.width / 2) * cardWidth),
    top: round(cell.height / 2 - (view.top + view.height / 2) * cardHeight),
    width: round(cardWidth),
    height: round(cardHeight),
    cardRatio: ART_CUT_CARD_RATIO,
    view,
    cell,
  };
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
 * properties, and the same card box `artCardBox` returns, told as percentages of the
 * cell: the visible region covers the box with its centre at the centre, exactly as
 * the stylesheet does.
 */
export function artTileImageStyles(rectangle, options = {}) {
  const cellAspect = options.cellAspect === undefined
    ? ART_TILE_ASPECT_WIDE
    : (Number(options.cellAspect) || artRectAspect(asRect(rectangle)));
  const box = artCardBox(rectangle, { cellAspect, fit: options.fit, cellWidth: 100 });
  return {
    position: 'absolute',
    display: 'block',
    width: `${round((100 * box.width) / box.cell.width)}%`,
    height: 'auto',
    'max-width': 'none',
    'aspect-ratio': `${round(ART_CUT_CARD_RATIO)}`,
    'object-fit': 'fill',
    left: `${round((100 * box.left) / box.cell.width)}%`,
    top: `${round((100 * box.top) / box.cell.height)}%`,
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
