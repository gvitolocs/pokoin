/**
 * Album-tile frame families: the picture rectangle each frame wears.
 *
 * A row is `rect` (fractions of the leftover scan: left, top, width, height)
 * plus `status`:
 *   `measured`     — a pixel measurement of this frame recorded in the repo;
 *                    do not change it without a new measurement.
 *   `provisional`  — an estimate, to be replaced with a measurement from the
 *                    /artwork/cuts contact sheet before it ships.
 * `firstAttack` names the card-height fraction where the row below the picture
 * begins; a two-row rectangle never reaches it.
 *
 * `fallback: true` marks the row a print with no recognized era is pushed to.
 * Its numbers are measured, but the tile wearing them was not measured, so
 * `art-cut.js` reports that tile as `fallback` and never as `measured`.
 *
 * `ART_WINDOW_FAMILIES` sizes the one-row illustration box.
 * `ART_FULL_ART_FAMILIES` sizes the two-row painting cell; those rectangles are
 * portrait, at `ART_TALL_RECT_ASPECT`, so the cell shows each one whole.
 * Which row applies is `art-cut.js`'s resolver — this file only holds the
 * numbers, so a re-measure is a diff here.
 */

/** Shared reference window / Scarlet & Violet → Mega window (SV Sprigatito 237709). */
export const ART_RECT_MODERN = { left: 0.086, top: 0.126, width: 0.828, height: 0.338 };

/**
 * The band a card with no illustration window is drawn from: a painting fills the
 * one-row cell instead. Derived so the cell fills the tile edge to edge, never
 * measured against a frame — which is why its row is provisional.
 */
export const ART_RECT_PAINTING = { left: 0.055, top: 0.157, width: 0.89, height: 0.456 };

/**
 * A full art is taller than it is wide, so the two-row rectangles keep this
 * width-per-height. In the grid a two-row cell is one column wide and two row
 * heights plus one row gap tall; over columns from 158 to 346 logical pixels that
 * box measures 0.666 to 0.683 wide-per-height, while `ART_TILE_ASPECT_TALL` (the
 * same cell with no gap) is 0.698. A rectangle at this aspect therefore loses at
 * most 1.5% of its width to the cell and none of its height.
 */
export const ART_TALL_RECT_ASPECT = 0.674;

/** A two-row rectangle starts below the name plate and ends above the first attack. */
export const ART_TALL_RECT_TOP = 0.10;
export const ART_TALL_RECT_BOTTOM = 0.70;

/** A rectangle this wide, in card fractions, shows a whole card: never a picture. */
export const ART_CONTENT_MAX = 0.98;

/**
 * One-row illustration window, keyed by family id.
 *
 * A `provisional` row that names `inherits` is an estimate of a frame the measured
 * row it inherits from approximates: the tile keeps drawing the inherited numbers
 * until this row is measured, so no frame that already fits moves on the strength
 * of an estimate. A provisional row without `inherits` carries the numbers it
 * always carried and is simply waiting to be confirmed.
 */
export const ART_WINDOW_FAMILIES = {
  wotc: {
    rect: { left: 0.132, top: 0.176, width: 0.736, height: 0.276 },
    status: 'measured',
    note: 'Base Alakazam 55574 (1260x1760 -> 166,310 927x486).',
  },
  neo: {
    rect: { left: 0.082, top: 0.152, width: 0.836, height: 0.358 },
    status: 'measured',
    note: 'SI Wartortle 127870 + Neo Ampharos 123587.',
  },
  ecard: {
    rect: { left: 0.132, top: 0.152, width: 0.748, height: 0.302 },
    status: 'measured',
    note: 'Expedition Alakazam 118548.',
  },
  'ex-early': {
    rect: { left: 0.072, top: 0.112, width: 0.856, height: 0.318 },
    status: 'measured',
    note: 'EX Emerald Blaziken 115739; 2003-2005 Ruby/Sapphire/FireRed/Emerald.',
  },
  'ex-late': {
    rect: { left: 0.075, top: 0.15, width: 0.85, height: 0.27 },
    status: 'provisional',
    inherits: 'ex-early',
    note: '2006-2007 EX batch (Deoxys, Legend Maker, Delta Species, Crystal Guardians, EX Dragon, EX Channel, Power Keepers): deeper name plate, bottom stops above the STAGE / Illus. overlay.',
  },
  'pop-1-5': {
    rect: { left: 0.078, top: 0.152, width: 0.844, height: 0.3 },
    status: 'provisional',
    inherits: 'ex-early',
    note: 'Japanese POP Series 1-5 (2005-2006): the DP band height under this frame plate.',
  },
  dp: {
    rect: { left: 0.078, top: 0.128, width: 0.844, height: 0.338 },
    status: 'measured',
    note: 'DP Dialga 113939; also POP Series 6-9.',
  },
  hgss: {
    rect: { left: 0.078, top: 0.128, width: 0.844, height: 0.33 },
    status: 'provisional',
    inherits: 'dp',
    note: 'HeartGold SoulSilver / Call of Legends: plate marginally deeper than DP1.',
  },
  bw: {
    rect: { left: 0.082, top: 0.132, width: 0.836, height: 0.33 },
    status: 'provisional',
    inherits: 'modern',
    note: 'Black & White (2011-2013).',
  },
  xy: {
    rect: { left: 0.086, top: 0.13, width: 0.828, height: 0.33 },
    status: 'provisional',
    inherits: 'modern',
    note: 'XY (2014-2016): the yellow era border insets the painting about a point lower than SV.',
  },
  sm: {
    rect: ART_RECT_MODERN,
    status: 'measured',
    note: 'Sun & Moon shares the measured modern window.',
  },
  swsh: {
    rect: ART_RECT_MODERN,
    status: 'measured',
    note: 'Sword & Shield shares the measured modern window.',
  },
  sv: {
    rect: ART_RECT_MODERN,
    status: 'measured',
    note: 'Scarlet & Violet / Mega Evolution: the exemplar measurement.',
  },
  'jp-promo': {
    rect: { left: 0.08, top: 0.14, width: 0.84, height: 0.32 },
    status: 'provisional',
    inherits: 'modern',
    note: 'Japanese promo and old-frame prints whose set title no era matches (M-P, SM-P, BP, S-P, deck kits): these frames sit lower than the western window.',
  },
  'amazing-rare': {
    rect: { left: 0.07, top: 0.102, width: 0.86, height: 0.358 },
    status: 'provisional',
    note: 'Sword & Shield Amazing Rare: the illustration box sits above an attack sheet, so the band runs higher and shorter than a window. Never measured on the frame.',
  },
  painting: {
    rect: ART_RECT_PAINTING,
    status: 'provisional',
    note: 'A card with no illustration window: the band its painting is drawn from, sized so it fills the one-row cell. Derived, not measured on a frame.',
  },
  modern: {
    rect: ART_RECT_MODERN,
    status: 'measured',
    fallback: true,
    note: 'Reference window: last resort for a print whose set title no era matches, so a tile wearing it has no measured frame.',
  },
};

/** The row a print whose set title matches no era is drawn from. */
export const ART_LAST_RESORT_WINDOW_FAMILY = 'modern';

/** TCG era id (market/src/tcg-eras.js) -> window family id. */
export const ART_ERA_WINDOW_FAMILIES = {
  Original: 'wotc',
  Neo: 'neo',
  'Legendary Collection': 'wotc',
  'VS / web': 'wotc',
  'e-Card': 'ecard',
  EX: 'ex-early',
  'Diamond & Pearl': 'dp',
  Platinum: 'dp',
  'HeartGold & SoulSilver': 'hgss',
  'Call of Legends': 'hgss',
  'Black & White': 'bw',
  XY: 'xy',
  'Sun & Moon': 'sm',
  'Sword & Shield': 'swsh',
  'Scarlet & Violet': 'sv',
  'Mega Evolution': 'sv',
  Other: 'modern',
};

/**
 * Set-name rules, in order, matched against the hyphen-compacted
 * `${slug} ${set}` haystack. The era is only ever a proxy for the frame, so a
 * family whose frame differs from its block's is named here.
 *
 * A rule points at a family, never at numbers: until that family is measured it
 * borrows the numbers of the row it was carried from, so naming a set here changes
 * what the sheet reports long before it changes a tile.
 */
export const ART_SET_WINDOW_RULES = [
  { family: 'pop-1-5', test: /(?:^|-)pop-series-[1-5](?:-|$)/, note: 'POP Series 1–5 (2005–2006) reads as the EX era but wears a DP-era frame.' },
  { family: 'dp', test: /(?:^|-)pop-series-[6-9](?:-|$)/, note: 'POP Series 6–9 (2006–2008) is the measured DP window.' },
  { family: 'ex-late', test: /(?:^|-)deoxys(?:-|$)/, note: 'Deoxys (2005)' },
  { family: 'ex-late', test: /legend-maker/, note: 'Legend Maker (2006)' },
  { family: 'ex-late', test: /delta-species/, note: 'Delta Species (2006)' },
  { family: 'ex-late', test: /crystal-guardians/, note: 'Crystal Guardians (2006)' },
  { family: 'ex-late', test: /(?:^|-)ex-dragon(?:-|$)/, note: 'EX Dragon / EX Dragon Frontiers (2006–2007)' },
  { family: 'ex-late', test: /(?:^|-)ex-channel(?:-|$)/, note: 'EX Channel (2007)' },
  { family: 'ex-late', test: /power-keepers/, note: 'Power Keepers (2007, POP Series 5)' },
  { family: 'ex-early', test: /(?:^|-)fire-red(?:-|$)/, note: 'FireRed (2004) wears the measured early-EX frame' },
  { family: 'ex-early', test: /(?:^|-)leaf-green(?:-|$)/, note: 'LeafGreen (2004) wears the measured early-EX frame' },
  { family: 'ex-late', test: /holon-phantoms/, note: 'Holon Phantoms (2004) sits between the two EX frames' },
  { family: 'ex-late', test: /frontier-brain/, note: 'Frontier Brain (2004) sits between the two EX frames' },
  { family: 'dp', test: /stormfront/, note: 'Stormfront (2007) is the first DP block set: the measured DP frame.' },
  // Sets the era table alone reads as its block proxy. Each names the row whose frame
  // the set wears, so the sheet reports the set and not the block; a rule that lands on
  // an unmeasured row changes no pixel until that row is measured, because the era's
  // measured frame is what those tiles drew before the rule existed.
  { family: 'sv', test: /(?:^|-)(?:fusion-strike|ranger-invasion)(?:-|$)/, note: 'Fusion Strike / Ranger Invasion (2022) are SV-era subsets on the modern plate.' },
  { family: 'ex-late', test: /(?:^|-)(?:red-slab|blue-slab|evolving-skies|dark-malers|aqua-misers)(?:-|$)/, note: 'The 2006–2007 EX batch by its Japanese / English subset names (Red Slab, Blue Slab, Sky.Storm, Dark Mewtwo … Aqua Mewtwo).' },
  { family: 'ex-late', test: /(?:^|-)ex-[24](?:-|$)/, note: 'EX 2 / EX 4 by set code: the later EX frame.' },
  { family: 'pop-1-5', test: /(?:^|-)battle-async(?:-|$)/, note: 'Battle Style / Battle Industrial series (2006): a POP-era plate on an EX-era card.' },
  { family: 'bw', test: /(?:^|-)(?:black-bolt|white-flare)(?:-|$)/, note: 'Black Bolt / White Flare (2011): the BW plate, named by its Japanese subset.' },
  { family: 'ex-early', test: /(?:^|-)(?:mysterious-rhyme|legend-clash)(?:-|$)/, note: 'Mysterious Mountain / Legend Call (2007–2008): the early-EX plate carried into the E block.' },
  { family: 'swsh', test: /(?:^|-)flash-of-fire(?:-|$)/, note: 'Flash of Fire (2022) is a Sword & Shield-era plate.' },
  { family: 'sv', test: /(?:^|-)(?:paldea|ancient-triumphant|future-flash|my-hi-tech-legacy|battle-styles|perfect-pokedex)(?:-|$)/, note: 'The 2023–2025 SV subsets: the measured modern window.' },
];

/** A Japanese print with no matching era wears the JP promo frame. */
export const ART_JAPANESE_WINDOW_FAMILY = 'jp-promo';

/** The two-row family a bleed card with no other match gets. */
export const ART_FULL_ART_DEFAULT_FAMILY = 'default';

/** A card is 63mm × 88mm, so a scan is 63/88 wide: every fraction converts through this. */
const CARD_RATIO = 63 / 88;

/** A portrait width, in card fractions, for a two-row rectangle of `height`. */
function tallWidth(height) {
  return Math.round(ART_TALL_RECT_ASPECT * height / CARD_RATIO * 1000) / 1000;
}

/** A two-row rectangle of `height` at `top`, centred on the card. */
function tallRect(height, top, firstAttack, note) {
  const width = tallWidth(height);
  return {
    rect: {
      left: Math.round((1 - width) / 2 * 1000) / 1000,
      top,
      width,
      height,
    },
    status: 'provisional',
    firstAttack,
    note,
  };
}

/**
 * Two-row painting rectangles, keyed by full-art family id. Every one starts
 * below the name and HP line (`ART_TALL_RECT_TOP`) and ends above the first
 * attack line (`firstAttack`, never below `ART_TALL_RECT_BOTTOM`), and every one
 * is cut to `ART_TALL_RECT_ASPECT` so the two-row cell shows it whole. None is
 * measured yet.
 */
export const ART_FULL_ART_FAMILIES = {
  'tag-team': tallRect(
    0.434,
    0.114,
    0.55,
    'SM Tag Team GX: two subjects side by side, and the energy row of the left-hand card starts about halfway down, so the picture stops there.',
  ),
  'gx-ex': tallRect(
    0.465,
    0.13,
    0.6,
    'Regular GX and XY/SM era ex full art: the picture ends above the attack sheet.',
  ),
  'v-vmax': tallRect(
    0.52,
    0.115,
    0.66,
    'V / VMAX / VSTAR / V-UNION: art bleeds under the damage counter, so this keeps the most height of any full-art row.',
  ),
  'ex-modern': tallRect(
    0.465,
    0.13,
    0.61,
    'Scarlet & Violet / Mega ex full art: shorter plates, attack text sits high.',
  ),
  illustration: tallRect(
    0.58,
    0.1,
    ART_TALL_RECT_BOTTOM,
    'Illustration Rare: art runs near the edges and the chrome is a thin overlay.',
  ),
  'special-illustration': tallRect(
    0.58,
    0.1,
    ART_TALL_RECT_BOTTOM,
    'Special Illustration Rare / Alt Art: the chrome is printed over the art, so the picture keeps its full height (Mega Feraligatr SIR 741824).',
  ),
  trainer: tallRect(
    0.54,
    0.14,
    0.68,
    'Supporter / item / stadium full art: trainer name bar above, rules box below.',
  ),
  default: tallRect(
    0.56,
    0.11,
    ART_TALL_RECT_BOTTOM,
    'A bleed card no full-art family claimed: the middle band of the painting.',
  ),
};

/**
 * Full-art families in order, first match wins. `test` runs against the
 * hyphen-compacted catalog haystack, `nameTest` against the card name,
 * `kind` limits the row to a card kind.
 */
export const ART_FULL_ART_RULES = [
  { family: 'tag-team', nameTest: 'tagTeam' },
  { family: 'trainer', kind: 'trainer' },
  { family: 'special-illustration', test: /special-illustration-rare|alt-art/ },
  { family: 'illustration', test: /illustration-rare/ },
  { family: 'v-vmax', nameTest: 'vFamily' },
  { family: 'ex-modern', nameTest: 'exModern' },
  { family: 'gx-ex', nameTest: 'gxOrEx' },
];

/** Two-row album cell: one 88-wide cell spanning two 63-high rows. */
export const ART_TILE_ASPECT_TALL = 88 / (2 * 63);

/** One-row album cell, a leftover rotated 90deg. */
export const ART_TILE_ASPECT_WIDE = 88 / 63;
