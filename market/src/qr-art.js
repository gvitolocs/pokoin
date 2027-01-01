/**
 * The sign-in page's QR: round dots, square corners (readers need those square) and an empty middle for Poko. One unit per
 * module, no quiet zone; the page puts it on a white tile with room around it.
 */
const HOLE = 9;

const inCorner = (x, y, n) => (x < 7 && y < 7) || (x >= n - 7 && y < 7) || (x < 7 && y >= n - 7);

/** SVG markup for `encodeQr(...)`. `paint` is a fill, such as `url(#id)`. `--k` orders the entrance from the middle. */
export function qrArtSvg(qr, paint = '#040d34') {
  const n = qr.size;
  const middle = (n - 1) / 2;
  const inHole = (x, y) => Math.abs(x - middle) <= (HOLE - 1) / 2 && Math.abs(y - middle) <= (HOLE - 1) / 2;
  const out = [];
  for (let y = 0; y < n; y += 1) {
    for (let x = 0; x < n; x += 1) {
      if (!qr.modules[y][x] || inCorner(x, y, n) || inHole(x, y)) continue;
      const k = Math.round(Math.hypot(x - middle, y - middle));
      out.push(`<rect x="${(x - 0.02).toFixed(2)}" y="${(y - 0.02).toFixed(2)}" width="1.04" height="1.04" rx=".4" fill="${paint}" style="--k:${k}"/>`);
    }
  }
  for (const [x, y] of [[0, 0], [n - 7, 0], [0, n - 7]]) {
    out.push(`<rect x="${x + 0.5}" y="${y + 0.5}" width="6" height="6" fill="none" stroke="${paint}" style="--k:24"/>`);
    out.push(`<rect x="${x + 2}" y="${y + 2}" width="3" height="3" fill="${paint}" style="--k:26"/>`);
  }
  return out.join('');
}
