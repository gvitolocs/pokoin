import { publicAssetSrc } from './filter-icons.js';

/**
 * The cards that float on the sign-in pages: picture, back, its page on Pokoin (each game has its own prefix, Pokémon has
 * none), glow, and where it hangs (percent across and down, turn, tilt, the side it flies in from).
 */
export const AUTH_CARDS = [
  { face: 'c0', back: 'b0', name: 'Charizard ex', to: '/marketplace/en/cards/522754/card-charizard-ex-special-illustration-rare-199-165-151', glow: '#ffb300', at: [9, 25, -13, 18, -320] },
  { face: 'c1', back: 'b1', name: 'Ahri - Nine-Tailed Fox', to: '/riftbound/marketplace/en/cards/691010/showcase-ahri-nine-tailed-fox-303s-origins', glow: '#4d6dff', at: [24.5, 90, 9, -16, -200] },
  { face: 'c2', back: 'b2', name: 'Nami', to: '/one-piece/marketplace/en/cards/488992/alternate-art-nami-op01-016a-op-01-romance-dawn', glow: '#58c8f2', at: [8.5, 75, 12, 20, -320] },
  { face: 'c3', back: 'b0', name: 'Umbreon VMAX', to: '/marketplace/en/cards/332906/card-umbreon-vmax-special-illustration-rare-215-203-evolving-skies', glow: '#ffd33d', at: [91.5, 25, 12, -20, 320] },
  { face: 'c4', back: 'b4', name: 'Stitch - Experiment 626', to: '/lorcana/marketplace/en/cards/666152/enchanted-stitch-experiment-626-220-reign-of-jafar', glow: '#58c8f2', at: [76, 91, -10, 16, 200] },
  { face: 'c5', back: 'b5', name: 'Blue-Eyes White Dragon', to: '/yugioh/marketplace/en/cards/651996/quarter-century-secret-rare-blue-eyes-white-dragon-000qsec-25th-anniversary-ultimate-kaiba-set', glow: '#ffd33d', at: [91.5, 76, -12, -18, 320] },
  { face: 'c6', back: 'b6', name: 'Traveling Chocobo', to: '/magic/marketplace/en/cards/664358/mythic-traveling-chocobo-551c-final-fantasy-collectors', glow: '#4d6dff', at: [24.5, 7, 7, 14, -120] },
  { face: 'c7', back: 'b7', name: 'Darth Vader - Unstoppable', to: '/star-wars/marketplace/en/cards/754592/common-darth-vader-unstoppable-777-a-lawless-time-variants', glow: '#ffb300', at: [72, 6.5, -7, -14, 120], wide: 1.3 },
];

/** A file of market/public, wherever this build serves it from. */
export const authAsset = (file) => publicAssetSrc(file);
export const cardPicture = (name) => authAsset(`signin/${name}.webp`);
