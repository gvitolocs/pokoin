import assert from 'node:assert/strict';
import test from 'node:test';
import { ART_CUT_BLEED_THUMB, POKEMON_ART_CUT, artCutFor } from './art-cut.js';
import { artworkCleanFullArtSrc, artworkFigureCutoutSrc, artworkFigureMaskSrc } from './art-figure-mask.js';
import { decodeFigureCutoutVersions, HEALED_FIGURE_CUTOUT_VERSIONS } from './figure-cutouts-manifest.js';
import { encodeFigureCutoutVersions } from '../../scripts/generate-figure-cutouts-manifest.mjs';
import { isFeatureAlbumArt, resolveArtLayout } from './art-layout.js';
import { groupArtworkRows } from './search-filters.js';

test('Pokemon V, VMAX, VSTAR, and V-UNION resolve to full-tile bleed even if stored as window', () => {
  const cases = [
    { name: 'Drapion V', set: 'Vivid Voltage', number: 'Ultra Rare | 106/185', art_layout: 'window' },
    { name: 'Umbreon V', set: 'Evolving Skies', number: 'Ultra Rare | 189/203', art_layout: 'window' },
    { name: 'Indeedee V', set: 'Shining Fates', number: 'Shiny Rare | SV114', art_layout: 'window' },
    { name: 'Arceus VSTAR', set: 'Brilliant Stars', number: 'Ultra Rare | 123/172', art_layout: 'window' },
    { name: 'Mewtwo V-UNION', set: 'SWSH Black Star Promos', number: 'SWSH159', art_layout: 'window' },
    { name: 'Unown V', set: 'Silver Tempest', number: 'Ultra Rare | 065/195', art_layout: 'window' },
  ];
  for (const card of cases) {
    assert.equal(resolveArtLayout(card), 'bleed', `${card.name} (${card.set}) should be bleed`);
    assert.equal(isFeatureAlbumArt(card), true, `${card.name} should be a full-height feature tile`);
  }
});

test('non-Pokemon V names and pre-BW Unown V stay non-bleed', () => {
  assert.equal(
    resolveArtLayout({ name: 'Unown V', set: 'Legends Awakened', number: '79/146', art_layout: 'window' }),
    'window',
  );
  assert.equal(
    resolveArtLayout({ name: 'Unown V LV.10', set: 'Neo Destiny', number: 'No.201', art_layout: 'window' }),
    'window',
  );
  assert.equal(
    resolveArtLayout({ name: 'V Guard Energy', set: 'Silver Tempest', number: '169/195', art_layout: 'window' }),
    'item',
  );
  assert.equal(
    resolveArtLayout({ name: 'Fire Starter Set V', set: 'V Starter Decks', art_layout: 'window' }),
    'window',
  );
});

test('WCD reprints with false pixel-bleed stay window and group into their artwork pile', () => {
  const genesectMain = {
    card_id: '249482',
    name: 'Genesect EX',
    expansion_name: 'Plasma Blast',
    expansion_number: 'Holo Rare | 11/101',
    version: 'v249482',
    art_layout: 'window',
  };
  const genesectWcd = {
    card_id: '640472',
    name: 'Genesect EX',
    expansion_name: 'World Championship Decks 2014',
    expansion_number: 'WCD 2014 | Andrew Estrada | 011/101',
    version: 'v249482',
    art_layout: 'bleed',
  };
  const deoxysMain = {
    card_id: '250050',
    name: 'Deoxys EX',
    expansion_name: 'Plasma Freeze',
    expansion_number: 'Holo Rare | 53/116',
    version: 'v222116',
    art_layout: 'window',
  };
  const deoxysWcd = {
    card_id: '651730',
    name: 'Deoxys EX',
    expansion_name: 'World Championship Decks 2013',
    expansion_number: 'WCD 2013 | Yugo Sato | 053/116',
    version: 'v222116',
    art_layout: 'bleed',
  };
  assert.equal(resolveArtLayout(genesectWcd), 'window');
  assert.equal(resolveArtLayout(deoxysWcd), 'window');
  assert.equal(groupArtworkRows([genesectMain, genesectWcd]).length, 1);
  assert.equal(groupArtworkRows([deoxysMain, deoxysWcd]).length, 1);
  // Genuine full-art WCD cards (GX/V/VSTAR) still remain bleed.
  assert.equal(
    resolveArtLayout({
      name: 'Tapu Lele GX',
      expansion_name: 'World Championship Decks 2017',
      expansion_number: 'WCD 2017 | Diego Cassiraga | 060/145',
      art_layout: 'bleed',
    }),
    'bleed',
  );
  assert.equal(
    resolveArtLayout({
      name: 'Regidrago VSTAR',
      expansion_name: 'World Championship Decks 2024',
      expansion_number: 'WCD 2024 | Evan Pavelski',
      art_layout: 'bleed',
    }),
    'bleed',
  );
});

test('artist-thumb surface centers full-art covers below HP bar while keeping framed cards in window', () => {
  const megumiPikachuEx = {
    name: 'Pikachu EX',
    set: 'Expansion Pack 20th Anniversary',
    number: 'Secret Rare | 094/087',
    artLayout: 'window',
  };
  const fiveBanTagTeam = {
    name: 'Pikachu & Zekrom GX',
    set: 'Tag Team GX: Tag All Stars',
    number: 'Ultra Rare | 221/173',
    artLayout: 'bleed',
  };
  const naokiFramed = {
    name: 'Pikachu',
    set: 'SM-P: Sun & Moon Promos',
    number: '249/SM-P',
    artLayout: 'window',
  };
  assert.deepEqual(artCutFor(megumiPikachuEx, 'artist-thumb'), ART_CUT_BLEED_THUMB);
  assert.deepEqual(artCutFor(fiveBanTagTeam, 'artist-thumb'), ART_CUT_BLEED_THUMB);
  assert.deepEqual(artCutFor(naokiFramed, 'artist-thumb'), POKEMON_ART_CUT);
});

test('XY Legendary (XY74–XY83) and Mythical (XY110–XY120) full-art promos resolve to bleed', () => {
  const cases = [
    { name: 'Reshiram', set: 'XY Black Star Promos', number: 'Holo Promo | XY74', art_layout: 'window' },
    { name: 'Latios', set: 'XY Black Star Promos', number: 'Holo Promo | XY79', art_layout: 'window' },
    { name: 'Arceus', set: 'XY Black Star Promos', number: 'Holo Promo | XY83', art_layout: 'window' },
    { name: 'Mew', set: 'XY Black Star Promos', number: 'Holo Promo | XY110', art_layout: 'window' },
    { name: 'Celebi', set: 'XY Black Star Promos', number: 'Holo Promo | XY111', art_layout: 'window' },
    { name: 'Meloetta', set: 'XY Black Star Promos', number: 'Holo Promo | XY120', art_layout: 'window' },
  ];
  for (const card of cases) {
    assert.equal(resolveArtLayout(card), 'bleed', `${card.name} (${card.number}) should be bleed`);
    assert.equal(isFeatureAlbumArt(card), true, `${card.name} should be a full-height feature tile`);
  }
  assert.equal(
    resolveArtLayout({ name: 'Meloetta', set: 'XY Black Star Promos', number: 'Holo Promo | XY193', art_layout: 'window' }),
    'window',
  );
});

test('Mega Evolution 2-card Legendary Stadium halves resolve to full-tile bleed', () => {
  const cases = [
    { name: 'Legendary Summit', set: 'Delta Reign', number: 'Uncommon | 096', art_layout: 'window' },
    { name: 'Legendary Summit (Left)', set: 'Delta Reign', number: 'Uncommon | 096', art_layout: 'window' },
    { name: 'Legendary Summit (Right)', set: 'Delta Reign', number: 'Uncommon | 097', art_layout: 'window' },
    { name: 'Legendary Summit', set: 'Storm Emeralda', number: '073/076', art_layout: 'window' },
    { name: 'Legendary Pyroduct (Left)', set: 'Delta Reign', number: 'Uncommon | 094', art_layout: 'window' },
    { name: 'Legendary Pyroduct Right)', set: 'Delta Reign', number: 'Uncommon | 095', art_layout: 'window' },
    { name: 'Legendary Lava Tube', set: 'Storm Emeralda', number: '075/076', art_layout: 'window' },
    { name: 'Legendary Trench (Left)', set: 'Delta Reign', number: 'Uncommon | 098', art_layout: 'window' },
    { name: 'Legendary Marine Trench', set: 'Storm Emeralda', number: '071/076', art_layout: 'window' },
  ];
  for (const card of cases) {
    assert.equal(resolveArtLayout(card), 'bleed', `${card.name} (${card.set}) should be bleed`);
    assert.equal(isFeatureAlbumArt(card), true, `${card.name} should be a full-height feature tile`);
  }
  assert.equal(
    resolveArtLayout({ name: 'Legend Box', set: 'Undaunted', number: 'Uncommon | 75/90', art_layout: 'window' }),
    'window',
  );
  assert.equal(
    resolveArtLayout({ name: 'Area Zero Underdepths', set: 'Stellar Crown', number: 'Uncommon | 131/142', art_layout: 'window' }),
    'window',
  );
});

test('artworkCleanFullArtSrc resolves only for bleed full-art cards with valid version', () => {
  assert.match(
    artworkCleanFullArtSrc({ name: 'Victini V', set: 'Battle Styles', number: '144/163', version: 'v308018' }),
    /^\/card-images\/fullart-clean\/v308018\.webp\?v=clean-\d+$/,
  );
  assert.equal(
    artworkCleanFullArtSrc({ name: 'Typhlosion', set: 'BREAKthrough', number: 'Holo Rare | 20/162', version: 'v221308', art_layout: 'window' }),
    '',
  );
  assert.equal(artworkCleanFullArtSrc({ name: 'Victini V', version: '../bad' }), '');
});

test('groupArtworkRows prefers colored printing over rainbow/secret/gold variants for pile cover', () => {
  const silvallyRainbow = {
    id: '226632',
    name: 'Silvally GX',
    set: 'Cosmic Eclipse',
    number: 'Rainbow Secret Rare | 262/236',
    rarity: 'Rainbow Secret Rare',
    rarityKind: 'rainbow',
    version: 'v226562',
    art_layout: 'bleed',
  };
  const silvallyColored = {
    id: '226562',
    name: 'Silvally GX',
    set: 'Cosmic Eclipse',
    number: 'Full-Art | 227/236',
    rarity: 'Full-Art',
    rarityKind: '',
    version: 'v226562',
    art_layout: 'bleed',
  };
  const [group] = groupArtworkRows([silvallyRainbow, silvallyColored]);
  assert.equal(group.cards.length, 2);
  assert.equal(group.cards[0].id, '226562');
  assert.equal(group.cards[1].id, '226632');

  // Sword & Shield Rainbow Secret Rare without "Rainbow" in rarity text still loses to colored Ultra Rare.
  const furisodeRainbow = {
    id: '455562',
    name: 'Furisode Girl',
    set: 'Silver Tempest',
    number: 'Secret Rare | 205/195',
    rarity: 'Secret Rare',
    version: 'v455560',
    art_layout: 'bleed',
  };
  const furisodeColored = {
    id: '455560',
    name: 'Furisode Girl',
    set: 'Silver Tempest',
    number: 'Ultra Rare | 190/195',
    rarity: 'Ultra Rare',
    version: 'v455560',
    art_layout: 'bleed',
  };
  const [furisodeGroup] = groupArtworkRows([furisodeRainbow, furisodeColored]);
  assert.equal(furisodeGroup.cards[0].id, '455560');

  // Standalone rainbow (e.g. when user filters by Rainbow rarity) stays intact.
  const [soloRainbow] = groupArtworkRows([silvallyRainbow]);
  assert.equal(soloRainbow.cards.length, 1);
  assert.equal(soloRainbow.cards[0].id, '226632');
});

test('artworkCleanFullArtSrc skips rainbow and gold variants sharing a colored version', () => {
  assert.equal(
    artworkCleanFullArtSrc({
      name: 'Silvally GX',
      set: 'Cosmic Eclipse',
      number: 'Rainbow Secret Rare | 262/236',
      rarity: 'Rainbow Secret Rare',
      rarityKind: 'rainbow',
      version: 'v226562',
      art_layout: 'bleed',
    }),
    '',
  );
  assert.match(
    artworkCleanFullArtSrc({
      name: 'Silvally GX',
      set: 'Cosmic Eclipse',
      number: 'Full-Art | 227/236',
      rarity: 'Full-Art',
      version: 'v226562',
      art_layout: 'bleed',
    }),
    /^\/card-images\/fullart-clean\/v226562\.webp\?v=clean-\d+$/,
  );
});

test('Prism Star and non-Energy ACE SPEC cards stay window even if stored as bleed', () => {
  assert.equal(
    resolveArtLayout({
      name: 'Xerneas ◇ Prism Star',
      set: 'Lost Thunder',
      number: 'Holo Rare | 144/214',
      art_layout: 'bleed',
    }),
    'window',
  );
  assert.equal(
    resolveArtLayout({
      name: 'Reboot Pod',
      set: 'Temporal Forces',
      number: 'Rare ACE | 158/162',
      art_layout: 'bleed',
    }),
    'window',
  );
  assert.equal(
    resolveArtLayout({
      name: 'Legacy Energy',
      set: 'Twilight Masquerade',
      number: 'Rare ACE | 167/167',
      art_layout: 'bleed',
    }),
    'item',
  );
});

test('artworkFigureCutoutSrc returns healed RGBA cutout URL only for curated versions and skips special foils', () => {
  assert.match(
    artworkFigureCutoutSrc({ name: "Erika's Oddish", version: 'v727338', art_layout: 'window' }),
    /^\/card-images\/figure-cutouts\/v727338\.webp\?v=heal-\d+$/,
  );
  assert.equal(
    artworkFigureCutoutSrc({ name: 'Bulbasaur', version: 'v502844' }),
    '',
  );
  assert.equal(
    artworkFigureCutoutSrc({ name: "Erika's Oddish", version: 'v727338', rarity: 'Rainbow Secret Rare' }),
    '',
  );
  assert.equal(
    artworkFigureCutoutSrc({ name: 'Bad', version: '../v727338' }),
    '',
  );
});


test('delta-encoded figure cutouts manifest round-trips large version sets cleanly', () => {
  const sample = ['v10', 'v224034', 'v224036', 'v782994', 'v900123', 'custom_1'];
  const { deltasB36, extra, count } = encodeFigureCutoutVersions(sample);
  assert.equal(count, 6);
  const decoded = decodeFigureCutoutVersions(deltasB36, extra);
  assert.deepEqual([...decoded].sort(), [...sample].sort());
  assert.equal(HEALED_FIGURE_CUTOUT_VERSIONS.has('v727338'), true);
  assert.equal(HEALED_FIGURE_CUTOUT_VERSIONS.has('v782994'), true);
  assert.equal(HEALED_FIGURE_CUTOUT_VERSIONS.has('v626540'), true);
});

test('artworkFigureMaskSrc suppresses broken rectangular legacy BiRefNet masks until healed by LoRA', () => {
  assert.equal(
    artworkFigureMaskSrc({ name: 'Kakuna', version: 'v316416', art_layout: 'window' }),
    '',
  );
  assert.match(
    artworkFigureMaskSrc({ name: 'Pikachu', version: 'v504088', art_layout: 'window' }),
    /^\/card-images\/figure-masks-clean\/v504088\.webp\?v=biref-\d+$/,
  );
});

test('Double Crisis Team Aqua Kyogre-EX and Team Magma Groudon-EX resolve to full-tile bleed while vintage non-EX stay window', () => {
  assert.equal(
    resolveArtLayout({
      name: "Team Aqua's Kyogre-EX",
      set: 'Double Crisis',
      rarity: 'Holo Rare',
      number: '6/34',
      art_layout: 'window',
    }),
    'bleed',
  );
  assert.equal(
    resolveArtLayout({
      name: "Team Magma's Groudon EX",
      set: 'Double Crisis',
      rarity: 'Holo Rare',
      number: '15/34',
      art_layout: 'window',
    }),
    'bleed',
  );
  assert.equal(
    resolveArtLayout({
      name: "Team Magma's Groudon",
      set: 'EX Team Magma vs Team Aqua',
      rarity: 'Holo Rare',
      number: '9/95',
      art_layout: 'window',
    }),
    'window',
  );
  assert.equal(
    resolveArtLayout({
      name: 'Pikachu',
      set: 'Generations',
      rarity: 'Ultra Rare',
      number: 'RC29/RC32',
      art_layout: 'window',
    }),
    'bleed',
  );
});

test('artworkFigureMaskSrc cache-busts healed cutout versions with FIGURE_CUTOUT_REV', () => {
  assert.match(
    artworkFigureMaskSrc({ name: 'Sawk', version: 'v673056', art_layout: 'bleed' }),
    /^\/card-images\/figure-masks-clean\/v673056\.webp\?v=heal-\d+$/,
  );
});
