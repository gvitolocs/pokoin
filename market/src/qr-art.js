/**
 * The sign-in page's QR: round dots, square corners (readers need those square) and an empty middle for Poko. One unit per
 * module, no quiet zone; the page puts it on a white tile with room around it. The dots come as a few shapes, one for each
 * distance from the middle, because several hundred separate ones are slow to draw.
 */
const HOLE = 9;
const RINGS = 8;

const inCorner = (x, y, n) => (x < 7 && y < 7) || (x >= n - 7 && y < 7) || (x < 7 && y >= n - 7);

/** A rounded square a touch larger than its module, so that neighbours meet. */
const DOT = 'h.24a.4.4 0 0 1 .4.4v.24a.4.4 0 0 1-.4.4h-.24a.4.4 0 0 1-.4-.4v-.24a.4.4 0 0 1 .4-.4z';
const dot = (x, y) => `M${(x + 0.38).toFixed(2)} ${(y - 0.02).toFixed(2)}${DOT}`;
const square = (x, y, size) => `M${x} ${y}h${size}v${size}h-${size}z`;

/** SVG markup for `encodeQr(...)`. `paint` is a fill, such as `url(#id)`. `--k` orders the entrance from the middle. */
export function qrArtSvg(qr, paint = '#040d34') {
  const n = qr.size;
  const middle = (n - 1) / 2;
  const inHole = (x, y) => Math.abs(x - middle) <= (HOLE - 1) / 2 && Math.abs(y - middle) <= (HOLE - 1) / 2;
  const rings = Array.from({ length: RINGS }, () => []);
  const reach = Math.hypot(middle, middle) + 0.01;
  for (let y = 0; y < n; y += 1) {
    for (let x = 0; x < n; x += 1) {
      if (!qr.modules[y][x] || inCorner(x, y, n) || inHole(x, y)) continue;
      rings[Math.floor((Math.hypot(x - middle, y - middle) / reach) * RINGS)].push(dot(x, y));
    }
  }
  const corners = [[0, 0], [n - 7, 0], [0, n - 7]]
    .map(([x, y]) => `${square(x, y, 7)}${square(x + 1, y + 1, 5)}${square(x + 2, y + 2, 3)}`).join('');
  return [...rings.map((dots) => dots.join('')), corners]
    .map((d, k) => (d ? `<path fill="${paint}" fill-rule="evenodd" d="${d}" style="--k:${k}"/>` : '')).join('');
}
