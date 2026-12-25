/**
 * Album-tile frame families: the picture rectangle each frame wears.
 *
 * A row is `rect` (fractions of the leftover scan: left, top, width, height)
 * plus `status`:
 *   `measured`     — a pixel measurement of this frame recorded in the repo;
 *                    do not change it without a new measurement.
 *   `provisional`  — an estimate carried from PA-C030 analysis 1, to be
 *                    replaced with a measurement from the /artwork/cuts
 *                    contact sheet before it ships.
 *
 * `window` families size the one-row illustration box; `fullArt` families size
 * the two-row painting cell. Which row applies is `art-cut.js`'s resolver —
 * this file only holds the numbers, so a re-measure is a diff here.
 */

/** Shared fallback / Scarlet & Violet → Mega window (SV Sprigatito 237709). */
export const ART_RECT_MODERN = { left: 0.086, top: 0.126, width: 0.828, height: 0.338 };

/**
 * One-row illustration window, keyed by family id. `inherits: 'era'` means the
 * row has no window of its own and the era row's window is used.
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
    note: 'SI Wartortle 127870 + Neo Ampharos 123587; locked by D000031.',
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
    note: '2006-2007 EX batch (Deoxys, Legend Maker, Delta Species, Crystal Guardians, EX Dragon, EX Channel, Power Keepers): deeper name plate, bottom stops above the STAGE / Illus. overlay.',
  },
  'pop-1-5': {
    rect: { left: 0.078, top: 0.152, width: 0.844, height: 0.3 },
    status: 'provisional',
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
    note: 'HeartGold SoulSilver / Call of Legends: plate marginally deeper than DP1.',
  },
  bw: {
    rect: { left: 0.082, top: 0.132, width: 0.836, height: 0.33 },
    status: 'provisional',
    note: 'Black & White (2011-2013).',
  },
  xy: {
    rect: { left: 0.086, top: 0.13, width: 0.828, height: 0.33 },
    status: 'provisional',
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
    note: 'Japanese promo and old-frame prints whose set title no era matches (M-P, SM-P, BP, S-P, deck kits): these frames sit lower than the western window.',
  },
  'amazing-rare': {
    rect: { left: 0.07, top: 0.102, width: 0.86, height: 0.358 },
    status: 'provisional',
    note: 'Sword & Shield Amazing Rare (class halfart): illustration box above the attack sheet; never measured on the frame.',
  },
  modern: {
    rect: ART_RECT_MODERN,
    status: 'measured',
    note: 'Last resort for a set title no era matches.',
  },
};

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
 * Set-name rules that beat the era row, in order, matched against the
 * hyphen-compacted `${slug} ${set}` haystack. The era is only ever a proxy for
 * the frame, so a family whose frame differs from its block's is named here.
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
];

/** A Japanese print with no matching era wears the JP promo frame. */
export const ART_JAPANESE_WINDOW_FAMILY = 'jp-promo';

/** The two-row family a bleed card with no other match gets. */
export const ART_FULL_ART_DEFAULT_FAMILY = 'default';

/**
 * Two-row painting rectangles, keyed by full-art family id. Every one starts
 * below the name and HP line and ends above the attack, rule and footer text:
 * `top >= 0.1` and `top + height <= 0.7` are asserted in art-cut.test.js.
 */
export const ART_FULL_ART_FAMILIES = {
  'tag-team': {
    rect: { left: 0.06, top: 0.15, width: 0.88, height: 0.55 },
    status: 'provisional',
    note: 'SM Tag Team GX: two subjects side by side in the middle third; analysis band y .15-.73, trimmed to the no-footer rule.',
  },
  'gx-ex': {
    rect: { left: 0.05, top: 0.13, width: 0.9, height: 0.57 },
    status: 'provisional',
    note: 'Regular GX and XY/SM era ex full art; analysis band y .13-.73, trimmed to the no-footer rule.',
  },
  'v-vmax': {
    rect: { left: 0.05, top: 0.11, width: 0.9, height: 0.59 },
    status: 'provisional',
    note: 'V / VMAX / VSTAR / V-UNION: art bleeds under the damage counter, so the bottom keeps as much as the rule allows.',
  },
  'ex-modern': {
    rect: { left: 0.05, top: 0.14, width: 0.9, height: 0.56 },
    status: 'provisional',
    note: 'Scarlet & Violet / Mega ex full art: shorter plates, attack text sits high.',
  },
  illustration: {
    rect: { left: 0.04, top: 0.1, width: 0.92, height: 0.6 },
    status: 'provisional',
    note: 'Illustration Rare: art runs near the edges and the chrome is a thin overlay.',
  },
  'special-illustration': {
    rect: { left: 0.04, top: 0.1, width: 0.92, height: 0.6 },
    status: 'provisional',
    note: 'Special Illustration Rare / Alt Art: analysis band y .08-.84 (Mega Feraligatr SIR 741824), trimmed at both ends to the no-plate and no-footer rule.',
  },
  trainer: {
    rect: { left: 0.06, top: 0.16, width: 0.88, height: 0.54 },
    status: 'provisional',
    note: 'Supporter / item / stadium full art: trainer name bar above, rules box below; analysis band y .16-.72, trimmed to the no-footer rule.',
  },
  default: {
    rect: { left: 0.05, top: 0.12, width: 0.9, height: 0.58 },
    status: 'provisional',
    note: 'A bleed card no full-art family claimed: the middle band of the painting.',
  },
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

/** One-row album cell, a leftover rotated 90deg (D00004F). */
export const ART_TILE_ASPECT_WIDE = 88 / 63;
