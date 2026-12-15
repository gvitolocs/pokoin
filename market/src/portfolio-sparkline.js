import { smoothHistoryPath } from './portfolio-history.js';

/** Polyline points for the header Dashboard preview's assets graph (260×88). No React. */
export function sparkline(days) {
  const values = days.map((day) => day.totalPkn);
  if (!values.length) return '';
  const max = Math.max(...values);
  const min = Math.min(...values);
  const span = Math.max(max - min, 1);
  const width = 260;
  const height = 88;
  return values.map((value, index) => {
    const x = values.length === 1 ? width / 2 : (index / (values.length - 1)) * width;
    const y = height - 6 - ((value - min) / span) * (height - 12);
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  }).join(' ');
}

/**
 * Rich SVG geometry for the header Assets sparkline: smooth curve, closed area
 * path for gradient fill, min/max extrema and per-point coordinates for hover
 * scrubbing.
 */
export function sparklineGeometry(days, {
  width = 260,
  height = 92,
  padX = 4,
  padTop = 10,
  padBottom = 8,
} = {}) {
  const list = Array.isArray(days) ? days : [];
  if (list.length < 2) return null;
  const values = list.map((day) => {
    const num = Number(day?.totalPkn);
    return Number.isFinite(num) && num > 0 ? num : 0;
  });
  let min = values[0];
  let max = values[0];
  let minIndex = 0;
  let maxIndex = 0;
  for (let i = 1; i < values.length; i += 1) {
    if (values[i] < min) {
      min = values[i];
      minIndex = i;
    }
    if (values[i] > max) {
      max = values[i];
      maxIndex = i;
    }
  }
  const span = max - min;
  const plotW = Math.max(1, width - padX * 2);
  const plotH = Math.max(1, height - padTop - padBottom);
  const baseY = height - padBottom;
  const coords = values.map((value, index) => {
    const x = padX + (index / (values.length - 1)) * plotW;
    const ratio = span > 0 ? (value - min) / span : 0.5;
    const y = baseY - ratio * plotH;
    return {
      x: Number(x.toFixed(1)),
      y: Number(y.toFixed(1)),
      value,
      date: String(list[index]?.date || ''),
      index,
    };
  });
  const linePath = smoothHistoryPath(coords);
  const first = coords[0];
  const last = coords[coords.length - 1];
  const areaPath = `${linePath} L ${last.x} ${baseY} L ${first.x} ${baseY} Z`;
  return {
    width,
    height,
    baseY,
    midY: Number((padTop + plotH / 2).toFixed(1)),
    topY: padTop,
    coords,
    linePath,
    areaPath,
    min,
    max,
    minIndex,
    maxIndex,
    first,
    last,
  };
}

/** Nearest point index for a pointer ratio in [0, 1] across the chart width. */
export function sparklineIndexAt(count, ratio) {
  if (!(count > 0)) return -1;
  if (count === 1) return 0;
  const clamped = Math.max(0, Math.min(1, Number(ratio) || 0));
  return Math.round(clamped * (count - 1));
}
