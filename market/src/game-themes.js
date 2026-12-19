/**
 * Distinct brand accent color + two-stop dark-space background tile gradient
 * for every supported TCG in market/src/game.js (all 54).
 *
 * Keeps white tile labels above WCAG AA contrast while giving every TCG an
 * unmistakable colored icon and tinted background tile in the 54-game picker.
 */
export const GAME_THEMES = Object.freeze({
  // Row 1
  pokemon:                 { accent: '#ffd33d', bgA: '#3a2b0d', bgB: '#26141a' },
  one_piece:               { accent: '#ff5c4d', bgA: '#3b151a', bgB: '#281a0e' },
  riftbound:               { accent: '#36e6ff', bgA: '#0d2e3d', bgB: '#121b33' },
  magic:                   { accent: '#ff8e3c', bgA: '#3b210e', bgB: '#24131c' },
  yugioh:                  { accent: '#be82ff', bgA: '#2a1842', bgB: '#1b1433' },
  lorcana:                 { accent: '#6faaff', bgA: '#13274a', bgB: '#22173d' },
  flesh_and_blood:         { accent: '#ff4967', bgA: '#3d1220', bgB: '#1f1018' },
  digimon:                 { accent: '#42b0ff', bgA: '#0f2c47', bgB: '#112233' },
  dragon_ball_super:       { accent: '#ff9f2e', bgA: '#3d250d', bgB: '#191d38' },
  vanguard:                { accent: '#4dd2ff', bgA: '#0d2e42', bgB: '#161f38' },
  star_wars:               { accent: '#ff6161', bgA: '#381519', bgB: '#171926' },
  union_arena:             { accent: '#f568c0', bgA: '#3b1533', bgB: '#211433' },

  // Row 2
  gundam:                  { accent: '#66adff', bgA: '#142847', bgB: '#2e1622' },
  sorcery:                 { accent: '#58db8f', bgA: '#123324', bgB: '#222616' },
  palworld:                { accent: '#3ce3be', bgA: '#0e3430', bgB: '#142336' },
  cyberpunk:               { accent: '#f7ec48', bgA: '#36330c', bgB: '#13262e' },
  weiss_schwarz:           { accent: '#f792b6', bgA: '#3b1a2a', bgB: '#22152b' },
  force_of_will:           { accent: '#a282ff', bgA: '#241a45', bgB: '#141e38' },
  world_of_warcraft:       { accent: '#f4bc47', bgA: '#36280f', bgB: '#122238' },
  battle_spirits_saga:     { accent: '#36d9b3', bgA: '#0d332c', bgB: '#1b1d36' },
  final_fantasy:           { accent: '#82ccff', bgA: '#142d45', bgB: '#1a2036' },
  star_wars_destiny:       { accent: '#eba54b', bgA: '#382510', bgB: '#241812' },
  the_spoils:              { accent: '#a2e346', bgA: '#233610', bgB: '#192214' },
  my_little_pony:          { accent: '#ff7ed0', bgA: '#3d1936', bgB: '#26173d' },

  // Row 3
  dragon_born:             { accent: '#ff7557', bgA: '#3b1a14', bgB: '#241524' },
  shadowverse_evolve:      { accent: '#907eff', bgA: '#1f1a45', bgB: '#152038' },
  grand_archive:           { accent: '#ff8093', bgA: '#3b1824', bgB: '#2b1d17' },
  universus:               { accent: '#52e69e', bgA: '#103628', bgB: '#142436' },
  buddyfight:              { accent: '#ffd257', bgA: '#3b2d0e', bgB: '#15243b' },
  wixoss:                  { accent: '#ff5c96', bgA: '#3d1327', bgB: '#24132e' },
  hololive:                { accent: '#38d9ff', bgA: '#0d3042', bgB: '#18203d' },
  elestrals:               { accent: '#4ee6c4', bgA: '#0f3430', bgB: '#292414' },
  metazoo:                 { accent: '#6ddb5c', bgA: '#173615', bgB: '#1e2414' },
  alpha_clash:             { accent: '#808eff', bgA: '#1a2047', bgB: '#172838' },
  rush_of_ikorr:           { accent: '#f79d42', bgA: '#3b240f', bgB: '#291716' },
  cookierun:               { accent: '#ffb74d', bgA: '#3d2810', bgB: '#2b1817' },

  // Row 4
  godzilla:                { accent: '#3cbaff', bgA: '#0e2b45', bgB: '#181c2b' },
  dragon_ball_z:           { accent: '#ffcf38', bgA: '#3d2e0c', bgB: '#2b1a10' },
  naruto:                  { accent: '#ff7d29', bgA: '#3d1f0d', bgB: '#241814' },
  kryptik:                 { accent: '#da70ff', bgA: '#321742', bgB: '#1b142e' },
  akora:                   { accent: '#3cd6cc', bgA: '#0e3334', bgB: '#182133' },
  lightseekers:            { accent: '#ffe361', bgA: '#38300e', bgB: '#1c242e' },
  bakugan:                 { accent: '#ff5260', bgA: '#3d131a', bgB: '#211524' },
  age_of_sigmar_champions: { accent: '#e8bc50', bgA: '#332810', bgB: '#1c1d2b' },
  gate_ruler:              { accent: '#ae75ff', bgA: '#281945', bgB: '#18182e' },
  argent_saga:             { accent: '#7cd8eb', bgA: '#132f3a', bgB: '#1c1e2e' },
  metax:                   { accent: '#ff6172', bgA: '#381520', bgB: '#15223b' },
  caster_chronicles:       { accent: '#c591ff', bgA: '#2c1b45', bgB: '#1a1833' },

  // Row 5
  exodus:                  { accent: '#4ede88', bgA: '#113422', bgB: '#15232b' },
  transformers:            { accent: '#52a8ff', bgA: '#132947', bgB: '#291529' },
  munchkin:                { accent: '#f29e4c', bgA: '#382311', bgB: '#241a14' },
  hellbreak:               { accent: '#ff553b', bgA: '#3d1410', bgB: '#211018' },
  chrono_clash:            { accent: '#5ce3d9', bgA: '#103436', bgB: '#262216' },
  zombie_world_order:      { accent: '#90e344', bgA: '#203610', bgB: '#1a2016' },
});

const DEFAULT_THEME = Object.freeze({
  accent: '#ffd33d',
  bgA: '#262230',
  bgB: '#171422',
});

export function gameTheme(gameOrId) {
  const id = typeof gameOrId === 'string' ? gameOrId : gameOrId?.id;
  return GAME_THEMES[id] || DEFAULT_THEME;
}

/** Inline CSS custom properties applied to a game tile or trigger button. */
export function gameThemeStyle(gameOrId) {
  const t = gameTheme(gameOrId);
  return {
    '--tcg-accent': t.accent,
    '--tcg-bg-a': t.bgA,
    '--tcg-bg-b': t.bgB,
  };
}
