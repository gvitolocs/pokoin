/** Delta-encoded base36 manifest of verified AI-healed, pixel-locked RGBA figure cutouts
 * served from `/card-images/figure-cutouts/<ver>.webp?v=<rev>` on both CDN origins.
 * Total verified versions: 16.
 * Regenerate via `node scripts/generate-figure-cutouts-manifest.mjs`. */
export const FIGURE_CUTOUT_REV = 'heal-1';

export const FIGURE_CUTOUT_V_DELTAS_B36 = '4sv6 1y8 l8i 4as 3n8 53s8 hiu 2oy gna 2 cwq wl2 daw 25ry 98e xpm';

export const FIGURE_CUTOUT_EXTRA = [];

export function decodeFigureCutoutVersions(
  deltasB36 = FIGURE_CUTOUT_V_DELTAS_B36,
  extra = FIGURE_CUTOUT_EXTRA,
) {
  const out = new Set();
  if (deltasB36) {
    let acc = 0;
    for (const tok of String(deltasB36).trim().split(/\s+/)) {
      if (!tok) continue;
      const delta = Number.parseInt(tok, 36);
      if (Number.isFinite(delta) && delta > 0) {
        acc += delta;
        out.add(`v${acc}`);
      }
    }
  }
  for (const v of extra) {
    if (v) out.add(v);
  }
  return out;
}

export const HEALED_FIGURE_CUTOUT_VERSIONS = decodeFigureCutoutVersions();
