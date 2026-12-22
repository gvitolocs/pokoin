import { priceSourceSeries } from './price-history.js';

const NEUTRAL_SERIES_LABELS = {
  cardmarket_offers: 'Market floor',
  cardtrader_ask: 'Market ask',
  cardmarket: 'Market trend',
  tcgplayer: 'US market',
  pokoin: 'Pokoin',
};

const SERIES_PRIORITY = [
  'cardmarket_offers',
  'cardtrader_ask',
  'cardmarket',
  'tcgplayer',
  'pokoin',
];

function num(value) {
  const n = Number(value);
  return Number.isFinite(n) && n > 0 ? n : null;
}

function pctDiff(a, b) {
  if (!Number.isFinite(a) || !Number.isFinite(b) || b <= 0) return null;
  return Math.round(((a - b) / b) * 1000) / 10;
}

function isoDaysAgo(days, now = new Date()) {
  const d = new Date(now.getTime() - days * 86_400_000);
  return d.toISOString().slice(0, 10);
}

/**
 * Pick the cleanest price history series for a drop-alert mini-graph and
 * compute window stats (low, high, trend %, and how the new price compares to
 * the window floor). Series names stay brand-neutral for Poko chat.
 */
export function buildDropChartStats(history, {
  condition = 'NM',
  language = 'EN',
  days = 90,
  newPricePkn = 0,
  now = new Date(),
} = {}) {
  const series = priceSourceSeries(history, {
    cmCondition: condition,
    cmLanguage: language,
    pkCondition: condition,
    pkLanguage: language,
  });
  if (!series.length) return null;

  const cutoff = days > 0 ? isoDaysAgo(days, now) : '';
  const ranked = [...series].sort((a, b) => {
    const ai = SERIES_PRIORITY.indexOf(a.key);
    const bi = SERIES_PRIORITY.indexOf(b.key);
    return (ai < 0 ? 99 : ai) - (bi < 0 ? 99 : bi);
  });

  let picked = null;
  let points = [];
  for (const line of ranked) {
    const filtered = cutoff
      ? line.days.filter((pt) => pt.day >= cutoff)
      : line.days;
    if (filtered.length >= 2) {
      picked = line;
      points = filtered;
      break;
    }
  }
  if (!picked) {
    picked = ranked[0];
    points = picked.days;
  }
  if (!points.length) return null;

  let lowPkn = Infinity;
  let highPkn = -Infinity;
  for (const pt of points) {
    if (pt.pkn < lowPkn) lowPkn = pt.pkn;
    if (pt.pkn > highPkn) highPkn = pt.pkn;
  }
  const firstPkn = points[0].pkn;
  const lastPkn = points[points.length - 1].pkn;
  const trendPct = points.length >= 2 ? pctDiff(lastPkn, firstPkn) : null;
  const vsLowPct = num(newPricePkn) ? pctDiff(Number(newPricePkn), lowPkn) : null;

  return {
    key: picked.key,
    label: NEUTRAL_SERIES_LABELS[picked.key] || 'Market history',
    color: picked.color || '#ffe270',
    days: points,
    lowPkn,
    highPkn,
    firstPkn,
    lastPkn,
    trendPct,
    vsLowPct,
  };
}

/**
 * Build smooth cubic-Bezier SVG coordinates for a compact Poko sparkline chart
 * with horizontal Old-price and New-price reference lines.
 */
export function buildSparklineGeometry(days, {
  width = 280,
  height = 92,
  padX = 8,
  padTop = 10,
  padBottom = 10,
  oldPricePkn = 0,
  newPricePkn = 0,
} = {}) {
  const list = Array.isArray(days) ? days.filter((d) => Number.isFinite(d?.pkn) && d.pkn > 0) : [];
  if (!list.length) return null;

  const vals = list.map((d) => d.pkn);
  if (num(oldPricePkn)) vals.push(Number(oldPricePkn));
  if (num(newPricePkn)) vals.push(Number(newPricePkn));

  let minV = Math.min(...vals);
  let maxV = Math.max(...vals);
  const span = maxV - minV;
  const padVal = span > 0 ? span * 0.14 : Math.max(minV * 0.12, 1);
  minV = Math.max(0, minV - padVal);
  maxV += padVal;
  const range = Math.max(maxV - minV, 1e-6);

  const plotW = Math.max(width - padX * 2, 10);
  const plotH = Math.max(height - padTop - padBottom, 10);
  const yOf = (v) => padTop + (1 - (v - minV) / range) * plotH;

  const pts = list.map((d, idx) => {
    const ratio = list.length === 1 ? 0.5 : idx / (list.length - 1);
    return {
      x: Math.round((padX + ratio * plotW) * 10) / 10,
      y: Math.round(yOf(d.pkn) * 10) / 10,
      day: d.day,
      pkn: d.pkn,
    };
  });

  // Smooth monotone-ish cubic spline between points.
  let linePath = `M ${pts[0].x} ${pts[0].y}`;
  for (let i = 1; i < pts.length; i += 1) {
    const prev = pts[i - 1];
    const curr = pts[i];
    const midX = Math.round(((prev.x + curr.x) / 2) * 10) / 10;
    linePath += ` C ${midX} ${prev.y}, ${midX} ${curr.y}, ${curr.x} ${curr.y}`;
  }
  const bottomY = Math.round((padTop + plotH) * 10) / 10;
  const areaPath = pts.length >= 2
    ? `${linePath} L ${pts[pts.length - 1].x} ${bottomY} L ${pts[0].x} ${bottomY} Z`
    : '';

  return {
    width,
    height,
    padX,
    bottomY,
    points: pts,
    linePath,
    areaPath,
    oldY: num(oldPricePkn) ? Math.round(yOf(Number(oldPricePkn)) * 10) / 10 : null,
    newY: num(newPricePkn) ? Math.round(yOf(Number(newPricePkn)) * 10) / 10 : null,
  };
}

const VERDICT_META = {
  likely_downballed: { badge: 'Likely downballed', tone: 'danger' },
  thin_market: { badge: 'Thin market', tone: 'warn' },
  market_dip: { badge: 'Real market dip', tone: 'ok' },
  unclear: { badge: 'Check chart', tone: 'neutral' },
};

/**
 * Combine server-stored drop insights with live 90-day chart stats so Poko's
 * downball opinion stays sharp even when server comps were sparse.
 */
export function resolvePokoDropOpinion(row, chartStats = null) {
  const ins = row?.insights && typeof row.insights === 'object' ? row.insights : {};
  let verdict = String(ins.verdict || 'unclear');
  let recommendedAction = String(ins.recommendedAction || (Number(row?.dropPct || 0) >= 20 ? 'restore' : 'keep'));
  let confidence = String(ins.confidence || 'low');
  let opinion = String(ins.opinion || '');

  const breaksFloor = chartStats && Number.isFinite(chartStats.vsLowPct) && chartStats.vsLowPct <= -10;
  const trendDown = chartStats && Number.isFinite(chartStats.trendPct) && chartStats.trendPct <= -8;

  if (breaksFloor && verdict !== 'likely_downballed') {
    verdict = 'likely_downballed';
    recommendedAction = 'restore';
    confidence = 'high';
    opinion = `Looks downballed — the new price breaks ${Math.abs(chartStats.vsLowPct).toFixed(0)}% below the recent chart floor. Restoring your old price avoids selling into a temporary lowball.`;
  } else if (breaksFloor && opinion && !opinion.includes('chart floor')) {
    opinion = `${opinion} It also sits ${Math.abs(chartStats.vsLowPct).toFixed(0)}% below the recent chart floor.`;
  } else if (verdict === 'unclear' && chartStats && trendDown && Number.isFinite(chartStats.vsLowPct) && chartStats.vsLowPct >= -6) {
    verdict = 'market_dip';
    recommendedAction = 'keep';
    confidence = 'medium';
    opinion = `Looks like a real market dip — the chart is down ${Math.abs(chartStats.trendPct).toFixed(0)}% over this window and your new price lines up with recent levels.`;
  }

  if (!opinion) {
    opinion = Number(row?.dropPct || 0) >= 20
      ? 'Steep single-day drop — check the price chart below before accepting this cut.'
      : 'Review the price chart below to decide whether to keep the new price or restore the old one.';
  }

  const meta = VERDICT_META[verdict] || VERDICT_META.unclear;
  return {
    verdict,
    badge: meta.badge,
    tone: meta.tone,
    recommendedAction: recommendedAction === 'restore' ? 'restore' : 'keep',
    confidence,
    opinion,
    soldMedianPkn: num(ins.soldMedianPkn),
    marketFloorPkn: num(ins.marketFloorPkn),
    marketTrendPkn: num(ins.marketTrendPkn) || num(ins.marketAvg30Pkn),
    usMarketPkn: num(ins.usMarketPkn),
    activeOffers: Number.isFinite(Number(ins.activeOffers)) && Number(ins.activeOffers) > 0 ? Number(ins.activeOffers) : null,
    vsSoldPct: Number.isFinite(Number(ins.vsSoldPct)) ? Number(ins.vsSoldPct) : null,
    vsMarketFloorPct: Number.isFinite(Number(ins.vsMarketFloorPct)) ? Number(ins.vsMarketFloorPct) : null,
  };
}
