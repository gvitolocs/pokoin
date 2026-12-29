/** Delta-encoded base36 manifest of verified AI-healed, pixel-locked RGBA figure cutouts
 * served from `/card-images/figure-cutouts/<ver>.webp?v=<rev>` on both CDN origins.
 * Total verified versions: 3445.
 * Cut-outs withdrawn after review (`scripts/data/figure-cutouts-withdrawn.txt`) are subtracted on
 * every run, so they are never listed even while their files remain in the source directory.
 * A version listed here is still refused for the printings named by
 * `market/src/figure-cutouts-denied.js`: a cut-out is one printing's picture, and the others of the
 * version are being shown something that is not theirs.
 * Regenerate via `node scripts/generate-figure-cutouts-manifest.mjs --dir <figure-cutouts> --rev <heal-N>` (--rev required). */
export const FIGURE_CUTOUT_REV = 'heal-22';

export const FIGURE_CUTOUT_V_DELTAS_B36 = [
  '4pjq g c a 12 c 54 4 2 2 2 2 2 2 2 2 2 6 16 9m ku 2 2 2 2 2 2 2 2 2 u gi 2 2 2 2 2 2 2 2 2 2 2 4w 2a',
  '2 1da 2 2 2 2 2 2 4 3u a 2 e 1i 2m 2 1q e e i m 3a 2 4 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 6 g 6 8 s f2 1i',
  'a 1u u 12 1q a i 18 m 4q 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 c 8 2 2 2 2 1e a 1y 1e a 2q 3g 3o 1i 1e 4 q',
  '4y 2 2 2 2 2 2 2 2 2 2 4 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 y a 32 1q 1m u m q e 1q',
  '16 2 2 2 2 4 2 2 2 2 6 c 2 q he 2 2 2 2 2 3a ig s 24 e a e 1u 2 2 2 2 2 4 6 2 bg 3s 2 2 2 2 2 gg tk',
  'bw 3w 2w0 zi u aa 2 2 2 2 2 2 rk 4u 2 2 2 2 2 2 2 2 2 10 am 2 2 2 2 2 2 2 u 2g e 3g 1u k a u i 2e 2',
  '2 2 2 2 2 2 2 2 2 2 2 6 8 6 2 4 2 2 5k as 2 2 2 2 2 2 4 10 m 24 c 68 a e4 e 1q q 6 12 a 1i 16 q u 1m',
  '1q 2 2 2 2 2 4 2 2 2 2 2 2 2 6 a 8 8 4 1c a su 6o a i 6 e 16 i m 6 2e 2 2 3m 2 4 2 2 8 2 4 2 2 a 4 4',
  '4 8 2 8 4 2 2 2 2 4 4 8 1bq g 1a 12 u u 2u 1a 2i y 6 1s 10 3o 2 2 2 4 2 2 2 2 2 2 4 2 2 2 2 2 2 a i',
  '2 2 2 2 2 4 2 1x2 2 2 2 2 2 42 bk 2 2 2 pi 2 2 2 2 2 2 4 2 28 8y 2 2 2 2 2 cg 2 2 4 2 2 2 f4 2 2 2 2',
  'v4 8 12 4 e 18 1s 8 o g 1i s 6 6 10 34 2 2 2 4 2 2 2 2 2 4 2 2 2 18 q k 2 16 2 2 2 2 e0 10 16 g 1g o',
  '26 2i 2 2 2 4 2 2 2 2 2 1a s 4 2 14 2 2 2 2 2 2 1c 2 2 2 2 4 2 6 2 2 2 4 14 8 g s 2 2 2 2 2 2 y 8 2',
  'q 2 6 2 2 e 2 1w 2 2 2 6 2 2 2 2 6 q 2 8 2 2 4 2 2 e q 2 2 2 6 2 u 2 2 i 8 6 2 2 c 2 q 2 2 2 2 2 2 2',
  'q gm 1y 12 1e 1u 2 2 a 4 g u8 2 2 2 2 6 2 2 dq a 1a u q 22 i 1i y 16 12 32 2 2 6 2 2 2 2 2 2 a om u',
  '1m 2 2m 2 a 22 q 2 m i 1e 16 2 e 1y 2 6 2 1e 3i 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 i 2 4 2 2 6k 2 3e 12',
  '10 1i 1m 1i 2 y q q 46 2 2 4 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 a c 2 2 2 2 cq 2u 2i 2u 2q 2i 6 4 4',
  '2 2 2 2 2 2 2 2 2 6 e 2 2 2 2 2 2o 16 u 1m 2e e 2a 2q 6 16 12 12 y 1i 34 2 2 2 2 2 2 2 2 2 2 2 2 2 2',
  '2 2 2 2 2 2 2 2 u 4 2 2 aa 2m 12 1a q 1u 2 m 2 2y 22 2 m y i m u 62 2 2 4 2 2 2 2 2 2 2 2 2 2 2 2 2',
  '2 2 2 s 2 2 2 4 wa 2 2 4 14 1g i 2 u 2 k c 4 2 2 2 2 2 2 2 2 2 8 o 2 c c c 4 2 2 4 4 2 2 2 2 2 2 2 2',
  '1q 10 e o g w 2 uq 2 2 s 10 2 u q 2 m 18 a 2 2 28 2 1o 6 16 1u 2 1q 2e 2 6 2 4 2 2 2 4 2 2 4 2 2 2 2',
  '8 2 g 2 2 2 2 3ai 5s 42 e8 2 2ry dk 2 12q 1h8 g2 y 2 w c 8 o 2 2 q 2 14 2 2 2 2 2 2 2 2 g 2 5y i 1s',
  '23g 2 2 40 1o 6 4y 2a8 f6 4g im 7q 4o a 4c 1jm 1w 1g 2 2w 10 3a 1k 2 2 7q 5e 4 2 8 8 2 4 c 4 2ik e c',
  'g 6 2 g 2 c i 1k 2e 4 2 3fs 2 17e 2 2 s o 2 m 2 k 58 q y 14 1a 6 2s 2 4 2 2 2 2 2 2 2 2 2 4 2 2 2 2',
  '2 a g 2 2 2 2 2 1mw 2 2 2 2 6 1xk 4 2 2 5g c a 2 4 m 2 2 2 4 2 2 2 60 6 4 6 2 2 2 2 2 2 2 14o o 2 4',
  '2 1e 2 m 2 26 2 e 1e 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 a 4 g 4 2 a 2 10 2 1ym 2 os 2 3qm 2 o',
  '2 8 14 2 e a w 2 a i 2 e 4 2 8 g 2 c a 2 1y 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2',
  '2 2 2 2 4 2 2 2 2 2 6 4 4 y 2 4 2 2 2 2 2 2k e 3g a e 4o 6 4 2 2 3qs a 6 o 2m 4 2 2 g 2c 2 2 2 7s0 2',
  'a 2 e e 2 4 i 2 e k 2 a c 8 2 g g 2 4 2 a 2 k c a 2 2e 2 2 2 2 2 2 2 2 4 2 2 2 2 2 2 2 2 2 2 2 2 2 2',
  '2 6 2 2 2 2 2 2 2 2 2 4 8 6 6 6 4 c 4 2 2 2 2 2 150 2 2 2 64c ca 2 ce 18k8 u 2 2 6 q 2 6 2 2 1k 6 k',
  'y 2 2c o 2e y 2 1i 2 2 2 2 2 2 2 2 2 2 2 2 2 2 4 2 2 2 a k 2 2 a 2 2 2 2 4 6 2 1jk 2 768 2 2 2 4 2 2',
  '2 2 2 2 2 2 2 2 a e 6 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 1c a 2 g g 2 g 2 2 e 12 6 2 2 2 2 2 2',
  'w a 6 i o 2 2 2 2 2 2 2 2 2 4 4 2 2 a 8 2 2 4 2 2aa e 6ky 4 8 2 2 2 8 8 4 a 8 2 i 4 2 2 2 2 2 2 6 2',
  '2 4 4 a 6 2 2 m 2 2 c 2 2 2 c 2 2 9c 2 2 4 2 2 8 2 2 2 4 4 4 4 6 8 2 a 2 2 2 4 2 2 c 6 e 2 2 2 2 6 2',
  '2 8 6 16 a 2 2 a 2 2 g c c 8 2 8 2 4 802 2 14 2 4 2 2 w 2 2 6 6 y 2 21u 1q 2 2 h6 6 2 6 2 4 a 2 2 2',
  '2 2 2ns 2 2 2 g 8 a 6 a 2 2 4 6 2 a 4 4 2 6 4 2 c 2 2 2 8 6 2 2 4 8 4 2 2 4 k 6 a 4 g 6 4 4 2 4 m g',
  '2 2 g a c 4 2 8 2 4 2 2 2 14 2 2 10 6 a 4mq 3i 1u 10 38 28 16 eu 8 f6 4 6 2 m 2 2 6 6 4 4 2 4 2 6 6q',
  '2 2 8 2 4 2 g e 4 m 2 a 2 2 2 2 2 4 10 2 k 4 2 2 2 2 4 2 2 2 2 2 2 2 2 2 2 2 2 m 2 2 2 2 2 2 2 2 i 2',
  '2 2 4 2 8 2 2 2 2 4k dc 2 2 9o 1jy a e e g 4 2 6 2 4 2 4 2 2 2 4 2 2 2 2 2 4 2 2 2 2 i0 8 o 4 1c 2 2',
  '6 4 8 6 2 a 2 s 4 2 1q a 6 6 8 6 4 2 8 2 8 4 c 8 8 6 2 2 4 2 2 2 4 2 2 2 e g 2 4 e c 6 6 2 2 2 4 2 6',
  '2 4 c 4 2 2 6 2 2 4 8 w 2 2 2 4 m 6 a c 7ee 3q 2 3i 8 9w 1k 2 2 2 cy c c u 2 10 2 3i 2 5g 2 2 6 2 2',
  '4 2 2 6 2 5a 9u 3a 4 2 2 8 2 2 2 2 2 2 2 2 2 2 4 2 2 2 2 6 2 2 2 2 2 2 2 2 2 4 2 2 2 2 2 2 2 2 2 2 2',
  'y 2 2 12 2 32 1m 6 28 6q 6 6 a y 3m am 3a 98 g 8 cc 8 18 c 14 6 54 16 4 1c o w qo 2 4 4 4 2 2 2 2 2',
  '2 4 2 2 2 2 2 2 4 2 2 4 4m 1c 2 2 2 2 2 2 4 2 2 2 2 2 2 2 2 2 2 2 2 2 2 6 2 4 g4 fo 7m 2 8 2 1e 8',
  '1u6 2o 1c ba 2 2a y 4 2 2 74 26 2 a 9o fk 2 5g 4e xw ry 4 4e 2 e 2cm s fa 1k 10 4 2dq 74 2 2 2 2 2 4',
  '2 2 2 2 2 8 2 2 2 2 2 2 4 2 2 24i 1q a 4 2 2 2 4 6 8 e 6 3c 2 2 2 2 2 2 4 2 36 f4 6 a e 6 2 4 1e 8 c',
  '6 4 o 6 6 6 4 6 2 4 4ly 1e fa w 2 6 2 10 3ny 7u 2 2 2 2 2 4 4 2 4 2 2 2 2 2 2 2 2 2 2 2 2 a 2 6 2 6',
  '4 8 2 2 4 2 2 2 4 qy 5a 3ww pe e0 3s 4 6 2 2 2 2 4 2 6 4 4 2 2 2 2 2 2 2 2 2 2 2 2 e4 2 7gu c 8 2 e',
  '2 4 2 k 2 6 c 6 2 8 i 2 4 2 q 8 6 4 a 4 2 2 11o c 8 4 a 6 2 42 o 2 2 2 2 2 4 2 4 4 6 4 4 4 1x0 2 2 2',
  '2 8 20 86 2ei 16o a 2 2 4 3i 4 w k 16 i q 4 4 e e g 4 6 2 8 4 4 a 6 4 2 2 6 2 4 4 k 6 4 4 8 7c 4 2 4',
  '6 6 4 q o 8 8 6 4 6 6 y k 3fw e 340 q6 a g 2 4 2 2 6 2 2 2 2 2 2 2 4 2 2 4 6 2 2 2 2 2 6 2 2 2 2 3q0',
  '4g 2 c 1u 10 2 2e a 30 a 4 4 c 242 6 m 2 i zk 5e 4 2 2 2 2 2 2 2 2 2 2 2 6 2 2 4 2 2 2 2 2 2 2 2 74',
  '2 4 6 2 4 2 2 2 6 2 2 2 2 4 2 2 2 2 28m e ka 4y 5o0 bo 2 2 2 2 2 2 2 2k 2 2 m k 4 8i 3cg 3i 6 1y e 2',
  '2 8 4 a a 8 6 4 6 2 6 6 6 6 4 1ga 4 mi 19g va 4y 2 2 2 2 4 6 2 2 2 2 2 2 2 4 2 2 2 2 2 2 2 2 2 2 2 2',
  '23g 2 e 2g 1o 4 2 3xq 4 1g 2 2 2 2 2 2 2 2 2 2 2 4 4 2 4 2 4 2 4 8 2 4 6 2 6gu 38 a c s m 4 6 2 62 2',
  '2 2 2 8 8 8 8 4 4 6 6 2 4 a 2 6 4 2 4 2 6 2 4 4 m 17k 6xq a 2 2 2 2 2 2 2 2 2 4 4y 2 2 4 2 2 2 2 2 6',
  '2 6 6gs 20 2 2 2 2 2 44 2 2 12o 2 4 8 4 2 ai 2 4 2 6 6 4 4 2 2 4 4 6 ze i 4 4 g 2 c a 2 78u 2 4 2 4q',
  'i ec oi 4 2 2 4 2 2 20o 2 4 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 4 2 2 2 6 3u 4 6 2 2 2 2 2 2 2 1xo ni e 4',
  '6m wm 2 1py o u 10 2 8 au 1y 4 2 2 54 2 2 4 4e 2 2 1eu 2 6o j4 2 2 2 2 2 2 2 2 2 4 2 2 2 2 2 2 2 2',
  'da 23a 8 lu 26s 2 3fi 2 2 2 2 2 po 16 1d6 2 2 2 2 2 2 4 2 2 2 2 2 2 2 4 2 no 8 a 1lm 1k6 2 2 29k 6',
  '1o 6 5w 2 54 24 c m 24 e 6 4 2 2 2 2 6 2 2 2 2 2 2 2 4 2 2 4 2 2 2 2 8 2 2m0 4k z4 6 4 6 4 2 2 4 1c',
  '2 2 2 2 2 2 4 2gi m 2ww k 2 2 2 um 2 2 2 2 2 2 2 4 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 4 2 2 2 2',
  '2 2 2 2 2 2 2 2 2 2 2 2 2 6 7y 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 4',
  '2 2 2 4 2 2 2 4 2 2 2 2 2 2 2 2 4 2 2 2 2 2 2 2 6 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 4 2 2 2 2 2 2 2 2 4',
  '2 4 2 2 2 2 2 2 2 2 2 2 2 2 2 2 gg s 4 8 10s 54o 1ew p2 1wy 2 1co y 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2',
  '6 2 2 2 2 2 2 2 2 2 46 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 4 2 2 2 2 2 2 90 fi zi 16 ek 2 1b8 i',
  '3b6 e 6 hq 2 2 4 6 6k 2 e 8a g2 8 co 13g jm 2 2 2 2 2 4 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2',
  '2 2 2 2 jk i 4 2 81u 2 e 1i 24c 14y 2 2 2 2 6 1jy 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 4 2 2 6 2 2 6 2 4',
  '2 2 2 4 2 2 2 2 2 2 2 2 1uu 96 3dm 154 7g 2 2 2 2 2 2 2 2 2 2 4 2 2 2 2 2 2 2 2 2 2 6m 3be 8k 1lk 2',
  '2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 4 2 4 2 2 1ia i xq 4 ha y 6 4 aq e b2 qu 10',
  '12 6 i q 2 2dy yi 5y 1a 1s 1s 8m 6 96 98 7u 6 c 6 4 c 2 4 c 8 2 e 4 2 a 4 6 4s 2 1a0 2 4r4 4o 4 2 2',
  '2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 4 2 2 2 2 2 2 15a 7e 25e 2 2 2 2 2 2 2 2 bz4 2q 86 e e',
  '2fu 2 2 2 2 2 2 2 7g sw y r6 44 i4 2 2 2 2 2 2 2 4 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2',
  '14e 4zi 2 k 2 e 2 2 2 e2 2 12 4 2 2 c 2 2 2s8 o 8 4 44 2 2 2ci ds 6 2 2 6 4 4 2lc 2ti 32 3y 2 2 2 4',
  '34 2 2 2 2 2 4 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 8 2 2 2 2 47k 3w e e 13c 42 2 2 2 2 6 2 2 4 4 2',
  '2 2 2 2 2 2 4 2 2 2 2 4 2 2 10a 7pm 13m 54 w4 2s 2 2 2 70e 5a 4 4 yc g 31k 6 1fo 364 1ds 2 2 2 2 2 4',
  '2 2 4 2 2 2 2 2 2 2 2 2 2 4 2 2 8 4 2 2 2',
].join(' ');

export const FIGURE_CUTOUT_EXTRA = [];

export function decodeFigureCutoutNumbers(deltasB36 = '') {
  const out = new Set();
  if (deltasB36) {
    let acc = 0;
    for (const tok of String(deltasB36).trim().split(/\s+/)) {
      if (!tok) continue;
      const delta = Number.parseInt(tok, 36);
      if (Number.isFinite(delta) && delta > 0) {
        acc += delta;
        out.add(acc);
      }
    }
  }
  return out;
}

export function decodeFigureCutoutVersions(
  deltasB36 = FIGURE_CUTOUT_V_DELTAS_B36,
  extra = FIGURE_CUTOUT_EXTRA,
) {
  const out = new Set([...decodeFigureCutoutNumbers(deltasB36)].map((n) => `v${n}`));
  for (const v of extra) {
    if (v) out.add(v);
  }
  return out;
}

export const HEALED_FIGURE_CUTOUT_VERSIONS = decodeFigureCutoutVersions();
