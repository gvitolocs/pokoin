import { ARTOFPKM_FIGURE_MASK_REV, ARTOFPKM_FIGURE_MASK_VERSIONS } from './figure-masks-artofpkm.js';
import { resolveArtLayout } from './art-layout.js';

const FIGURE_MASK_REV = 'biref-20';
const CLEAN_FULLART_REV = 'clean-1';
const FIGURE_CUTOUT_REV = 'heal-1';

/** Versions that ship an AI-completed, pixel-locked RGBA cutout in figure-cutouts/
 * healing foreground occlusions (flowers, vines, roses) and clipped frame edges. */
export const HEALED_FIGURE_CUTOUT_VERSIONS = new Set([
  'v727338', // Erika's Oddish (Ascended Heroes)
  'v502564', // Parasect (151)
  'v567070', // Tangela (Twilight Masquerade)
  'v609300', // Meowstic (Surging Sparks)
  'v528764', // Exeggutor (Paldean Fates)
  'v782994', // Bastiodon IR (Pitch Black)
  'v254084', // Venusaur & Snivy GX (Yuka Morii SM229)
  'v224034', // Charizard GX (Burning Shadows)
  'v226562', // Silvally GX (Cosmic Eclipse)
  'v259656', // Celebi & Venusaur GX (Team Up)
  'v264380', // Pikachu EX (XY124)
  'v739304', // Venusaur & Snivy GX (Cosmic Eclipse 210/236)
  'v525274', // Shauntal (Paradox Rift)
  'v550338', // Bianca's Devotion (Temporal Forces)
  'v550340', // Salvatore (Temporal Forces)
  'v626540', // Eri (Prismatic Evolutions)
]);

const figureBoxLoads = new Map();

/** Transparent BiRefNet silhouette for the CLIP painting, never a rectangular crop.
 * Served from figure-masks-clean/ (exact art-cut window, anti-aliased alpha, hole-filled). */
export function artworkFigureMaskSrc(card = {}) {
  const version = String(card.version || card.version_set || '').trim();
  if (!/^[A-Za-z0-9._-]+$/.test(version)) {
    return '';
  }
  if (ARTOFPKM_FIGURE_MASK_VERSIONS.has(version)) {
    return `/card-images/figure-masks-artofpkm/${version}.webp?v=${ARTOFPKM_FIGURE_MASK_REV}`;
  }
  return `/card-images/figure-masks-clean/${version}.webp?v=${FIGURE_MASK_REV}`;
}


function isSpecialFoilVariant(card = {}) {
  const kind = String(card.rarityKind || card.rarity_kind || '').trim().toLowerCase();
  if (kind === 'rainbow' || kind === 'gold' || kind === 'ghost') return true;
  const blob = `${card.rarity || ''} ${card.number || ''}`.toLowerCase();
  return /\brainbow\b|hyper\s*rare|\bgold\b|ghost\s*rare/.test(blob);
}

/** Pixel-locked, AI-healed RGBA figure cutout for album hover pop-outs.
 * Returned only for explicitly verified versions in HEALED_FIGURE_CUTOUT_VERSIONS
 * so non-healed cards never issue extra requests. Skips rainbow/gold/ghost foils. */
export function artworkFigureCutoutSrc(card = {}) {
  const version = String(card.version || card.version_set || '').trim();
  if (!/^[A-Za-z0-9._-]+$/.test(version)) {
    return '';
  }
  if (!HEALED_FIGURE_CUTOUT_VERSIONS.has(version)) {
    return '';
  }
  if (isSpecialFoilVariant(card)) {
    return '';
  }
  return `/card-images/figure-cutouts/${version}.webp?v=${FIGURE_CUTOUT_REV}`;
}

/** Text- and chrome-free inpainted full-art WebP for album hover pop-outs.
 * Only exists for colored full-art (bleed) cards; non-bleed and rainbow/gold/ghost
 * foil variants return empty string (rainbow/gold still pop out using the shared
 * alpha figure mask without swapping their foil colors to the colored base). */
export function artworkCleanFullArtSrc(card = {}) {
  const version = String(card.version || card.version_set || '').trim();
  if (!/^[A-Za-z0-9._-]+$/.test(version)) {
    return '';
  }
  if (resolveArtLayout(card) !== 'bleed') {
    return '';
  }
  const kind = String(card.rarityKind || card.rarity_kind || '').trim().toLowerCase();
  if (kind === 'rainbow' || kind === 'gold' || kind === 'ghost') {
    return '';
  }
  const blob = `${card.rarity || ''} ${card.number || ''}`.toLowerCase();
  if (/\brainbow\b|hyper\s*rare|\bgold\b|ghost\s*rare/.test(blob)) {
    return '';
  }
  return `/card-images/fullart-clean/${version}.webp?v=${CLEAN_FULLART_REV}`;
}

/** Alpha bounding box of a full-card mask as card fractions {left, top, right, bottom}, or null if empty.
 * data = RGBA Uint8ClampedArray (ImageData.data), alpha > threshold counts as figure. */
export function figureAlphaBox(data, width, height, threshold = 127) {
  const w = Number(width) || 0;
  const h = Number(height) || 0;
  if (w <= 0 || h <= 0 || !data) return null;
  const pixels = Math.min(w * h, Math.floor(data.length / 4));
  let minX = w;
  let minY = h;
  let maxX = -1;
  let maxY = -1;
  for (let i = 0; i < pixels; i += 1) {
    if (data[i * 4 + 3] <= threshold) continue;
    const x = i % w;
    const y = (i - x) / w;
    if (x < minX) minX = x;
    if (y < minY) minY = y;
    if (x > maxX) maxX = x;
    if (y > maxY) maxY = y;
  }
  if (maxX < 0) return null;
  return {
    left: minX / w,
    top: minY / h,
    right: (maxX + 1) / w,
    bottom: (maxY + 1) / h,
  };
}

function round4(value) {
  return Math.round(value * 10000) / 10000;
}

/** Scale origin for the hover pop, as card fractions {x, y} rounded to 4 decimals.
 * Intersect the figure box with the visible crop (cut = {left, top, width, height}, card fractions) and return the
 * centre of that intersection; with no box or an empty intersection, return the crop centre. */
export function figureOrigin(box, cut) {
  const cropLeft = Number(cut?.left) || 0;
  const cropTop = Number(cut?.top) || 0;
  const cropWidth = Number(cut?.width) || 0;
  const cropHeight = Number(cut?.height) || 0;
  const fallback = {
    x: round4(cropLeft + cropWidth / 2),
    y: round4(cropTop + cropHeight / 2),
  };
  if (!box) return fallback;
  const left = Math.max(Number(box.left) || 0, cropLeft);
  const top = Math.max(Number(box.top) || 0, cropTop);
  const right = Math.min(Number(box.right) || 0, cropLeft + cropWidth);
  const bottom = Math.min(Number(box.bottom) || 0, cropTop + cropHeight);
  if (right <= left || bottom <= top) return fallback;
  return {
    x: round4((left + right) / 2),
    y: round4((top + bottom) / 2),
  };
}

function figureCanvas(width, height) {
  if (typeof OffscreenCanvas === 'function') return new OffscreenCanvas(width, height);
  if (typeof document !== 'undefined' && typeof document.createElement === 'function') {
    const canvas = document.createElement('canvas');
    canvas.width = width;
    canvas.height = height;
    return canvas;
  }
  return null;
}

async function readFigureBox(url) {
  let bitmap;
  try {
    const response = await fetch(url);
    if (!response.ok) return null;
    bitmap = await createImageBitmap(await response.blob());
    const srcW = bitmap.width;
    const srcH = bitmap.height;
    if (!srcW || !srcH) return null;
    const height = Math.min(srcH, 160);
    const width = Math.max(1, Math.round((srcW * height) / srcH));
    const canvas = figureCanvas(width, height);
    const ctx = canvas && canvas.getContext('2d', { willReadFrequently: true });
    if (!ctx) return null;
    ctx.drawImage(bitmap, 0, 0, width, height);
    const image = ctx.getImageData(0, 0, width, height);
    return figureAlphaBox(image.data, width, height);
  } catch {
    return null;
  } finally {
    if (bitmap && typeof bitmap.close === 'function') {
      try {
        bitmap.close();
      } catch {
        /* the box already resolved; a close failure is not a load failure */
      }
    }
  }
}

/** Browser only: fetch the mask (CDN sends Access-Control-Allow-Origin: *), decode with createImageBitmap, draw to an
 * OffscreenCanvas (fallback document.createElement('canvas')) downscaled so the height is at most 160px, read alpha
 * and resolve figureAlphaBox(...). Cache one Promise per URL in a module-level Map. Any failure resolves null (never
 * rejects, never logs noisily). Returns Promise.resolve(null) when fetch/createImageBitmap are unavailable (node). */
export function loadFigureBox(url) {
  if (typeof fetch !== 'function' || typeof createImageBitmap !== 'function') {
    return Promise.resolve(null);
  }
  const key = String(url || '');
  if (!key) return Promise.resolve(null);
  const cached = figureBoxLoads.get(key);
  if (cached) return cached;
  const pending = readFigureBox(key).then((box) => box ?? null, () => null);
  figureBoxLoads.set(key, pending);
  return pending;
}
