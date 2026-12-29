import { flagSrc } from './locale.js';
import { listingLanguageCode, rarityIconSrc } from './listing-meta.js';

/**
 * The SVG that names a rarity in a filter menu. Native `<option>` cannot hold an
 * image, so every desk that filters by rarity paints these instead.
 */
const HOLO_LIKE = /holo|foil|secret|ultra|super|special|alternate|\balt\b|illustration|\bsir\b|\bsar\b|\bir\b|manga|leader|mythic|legendary|gold|hyper|rainbow|shiny|full\s*art|ghost|starlight|quarter\s*century|\bqcr\b|collector|prismatic|enchanted|marvel|\bsec\b|\bsr\b|\bsp\b|\bssr\b|\bur\b|\bhr\b|\bar\b|\bchr\b|\bcsr\b|double\s*rare|triple\s*rare|ace\s*spec|radiant|amazing|prism|break|prime|legend|\blv\.?\s*x\b|\bex\b|\bgx\b|\bvmax\b|\bvstar\b/;

const PLAIN_LIKE = /common|uncommon|\bcard\b|basic|standard|normal/;

/** Print-family names, which are not listing languages and so miss listingLanguageCode. */
const PRINT_FAMILY_FLAG = {
  western: 'euus',
  japanese: 'jpko',
  chinese: 'zh',
  korean: 'ko',
  indonesian: 'id',
  thai: 'th',
};

/** Rarity icon for a catalog rarity name: "Illustration Rare" → holo.svg, "Rare" → other.svg. */
export function rarityAssetForName(rarity) {
  const name = String(rarity || '').trim().toLowerCase();
  if (!name) return '';
  if (/reverse/.test(name)) return rarityIconSrc('reverse');
  if (/promo/.test(name)) return rarityIconSrc('promo');
  if (/stamp|1st|first ed/.test(name)) return rarityIconSrc('stamped');
  if (HOLO_LIKE.test(name)) return rarityIconSrc('holo');
  if (PLAIN_LIKE.test(name)) return rarityIconSrc('standard');
  return rarityIconSrc('other');
}

/** Circular flag for a print family or a listing language; '' when there is none to paint. */
export function languageFlagSrc(value) {
  const raw = String(value || '').trim().toLowerCase();
  if (!raw) return '';
  const code = PRINT_FAMILY_FLAG[raw] || listingLanguageCode(raw);
  return code ? flagSrc(code) : '';
}

/** Public URL of a file vendored under market/public (game and brand marks). */
export function publicAssetSrc(path) {
  const base = (typeof import.meta !== 'undefined' && import.meta.env && import.meta.env.BASE_URL) || '/';
  return `${base}${String(path || '').replace(/^\/+/, '')}`;
}
