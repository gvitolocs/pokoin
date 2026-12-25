/**
 * Fixture threads for `?pokoPreview` on /messages (dev and localhost only).
 * Imported lazily, so none of it reaches the production bundle path.
 * Shapes follow ANALYSIS-C029 P1: the block lives at `metadata.list` under
 * `metadata.kind === 'ranked_list'`, gain amounts in PKN, spread amounts in each
 * market's own currency.
 *
 * The cards are the catalogue's own — id, set, number and scan come from
 * market/public/review/ocr-expansions.json — so the preview draws real pictures
 * and the store addresses are the shapes `identity.js` builds.
 */

/** id, name, set, number, scan — the catalogue's own path, served from the card CDN. */
const CARDS = {
  ampharos: ['474982', 'Ampharos ex', 'ex Starter Set: Fuecoco & Ampharos ex', '007/021', '/card-images/237491_ampharos-ex-007-021-ex-starter-set-fuecoco-ampharos-ex.jpg'],
  arcanine: ['280856', 'Arcanine ex', 'Mirage Forest', '16/086', '/card-images/140428_arcanine-ex.jpg'],
  armaldo: ['541602', 'Armaldo ex', 'ADV Promos', '013/ADV-P', '/card-images/270801_armaldo-ex-013-adv-promos.jpg'],
  ninetales: ['240666', 'Alolan Ninetales GX', 'Guardians Rising', '22/145', '/card-images/120333_alolan-ninetales-gx-full-v4.jpg'],
  azelf: ['244530', 'Azelf LV.X', 'Legends Awakened', '140/146', '/card-images/122265_azelf-lv-x-rare-holo-140-146-legends-awakened.jpg'],
  charizardEx: ['522138', 'Charizard ex', '151', '006/165', '/card-images/261069_charizard-ex-006-165-151.jpg'],
  blastoiseEx: ['522128', 'Blastoise ex', '151', '009/165', '/card-images/261064_blastoise-ex-009-165-151.jpg'],
  charizardVstar: ['469888', 'Charizard VSTAR', 'Crown Zenith', '019/159', '/card-images/234944_charizard-vstar-ultra-rare-019-159-crown-zenith.jpg'],
  charizardVmax: ['294510', 'Charizard VMAX', "Champion's Path", '074/073', '/card-images/147255_charizard-vmax-rainbow-rare-074-073-champion-s-path.jpg'],
  rayquaza: ['470100', 'Rayquaza VMAX', 'Crown Zenith', '101/159', '/card-images/235050_rayquaza-vmax-ultra-rare-101-159-crown-zenith.jpg'],
  blastoise: ['222298', 'Blastoise', 'Base Set', '2/102', '/card-images/111149_blastoise-rare-holo-2-102-base-set.jpg'],
  charizardGx: ['224034', 'Charizard GX', 'Burning Shadows', '20/147', '/card-images/112017_charizard-gx-full-v4.jpg'],
  espeon: ['224614', 'Espeon', 'Call of Legends', '4/95', '/card-images/112307_espeon-full-v4.jpg'],
  lucario: ['227208', 'Lucario LV.X', 'DP Black Star Promos', 'DP12', '/card-images/113604_lucario-lv-x-full-v4.jpg'],
  mew: ['517396', 'Mew ex', '151', '205/165', '/card-images/258698_mew-ex-hyper-rare-205-165-151.jpg'],
};

const DAY = '2026-12-25';

/** PKN at the site's peg, so the preview reads the same money the design writes. */
function eurAsPkn(eur) {
  return Math.round(eur / 0.005);
}

function card(key) {
  const [cardId, name, setName, cardNumber, image] = CARDS[key];
  return { cardId, name, setName, cardNumber, image };
}

/** `?pokoPreview=list-gain`: rank, card, the two PKN asks, the gain. */
const GAIN_PERIODS = {
  1: [
    [1, 'charizardEx', 4780, 5620, 17.6],
    [2, 'espeon', 1240, 1436, 15.8],
    [3, 'lucario', 2100, 2394, 14.0],
    [4, 'armaldo', 2210, 2476, 12.0],
    [5, 'mew', 18400, 20430, 11.0],
    [6, 'blastoise', 512000, 563200, 10.0],
  ],
  7: [
    [1, 'azelf', 1880, 3010, 60.1],
    [2, 'ampharos', 772, 1188, 53.9],
    [3, 'ninetales', 1416, 2004, 41.5],
    [4, 'arcanine', 48256, 66120, 37.0],
    [5, 'charizardVmax', 92400, 124800, 35.1],
    [6, 'armaldo', 1236, 1628, 31.7],
    [7, 'rayquaza', 28300, 35700, 26.1],
    [8, 'espeon', 1240, 1520, 22.6],
    [9, 'mew', 18400, 21900, 19.0],
    [10, 'blastoiseEx', 6740, 7860, 16.6],
  ],
  30: [
    [1, 'ampharos', eurAsPkn(3.86), eurAsPkn(13.68), 254.4],
    [2, 'arcanine', eurAsPkn(241.28), eurAsPkn(641.28), 165.8],
    [3, 'armaldo', eurAsPkn(6.18), eurAsPkn(13.52), 118.8],
    [4, 'ninetales', eurAsPkn(7.08), eurAsPkn(14.26), 101.4],
    [5, 'azelf', eurAsPkn(9.40), eurAsPkn(17.90), 90.4],
    [6, 'charizardGx', 214000, 384000, 79.4],
    [7, 'charizardVstar', 42600, 71900, 68.8],
    [8, 'rayquaza', 28300, 44100, 55.8],
    [9, 'mew', 6740, 9660, 43.3],
    [10, 'blastoise', 512000, 715000, 39.6],
  ],
};

/** What each period is called, and the day its first observation sits on. */
const GAIN_META = {
  1: { window: 'last 24 hours', from: '2026-12-24' },
  7: { window: 'last 7 days', from: '2026-12-18' },
  30: { window: 'last 30 days', from: '2026-11-25' },
};

/** `?pokoPreview=list-spread`: rank, card, buy EUR, sell USD, spread, and one row without links. */
const SPREAD_ROWS = [
  [1, 'ampharos', 12.40, 21.90, 42.3, true],
  [2, 'armaldo', 6.18, 11.40, 58.2, true],
  [3, 'ninetales', 7.08, 12.90, 55.3, true],
  [4, 'azelf', 9.40, 16.80, 51.7, true],
  [5, 'charizardVstar', 412.00, 690.00, 46.8, true],
  [6, 'rayquaza', 268.00, 431.00, 42.9, false],
  [7, 'arcanine', 241.28, 372.00, 36.5, true],
  [8, 'charizardVmax', 28.40, 41.20, 30.8, true],
  [9, 'espeon', 62.00, 87.50, 28.5, true],
  [10, 'blastoise', 44.00, 72.00, 22.2, true],
];

function slugify(name) {
  return name.toLowerCase().replace(/[^a-z0-9]+/g, '-');
}

function cardPath(one) {
  return `/card/${one.cardId}-${slugify(one.name)}`;
}

/** Cardmarket search, the way `cardmarketSearchUrl` writes it. */
function cardmarketUrl(one) {
  const search = new URLSearchParams({ searchString: `${one.name} ${one.cardNumber}` });
  return `https://www.cardmarket.com/en/Pokemon/Products/Search?${search}`;
}

/** TCGplayer search, the way `tcgplayerSearchUrl` writes it. */
function tcgplayerUrl(one) {
  const search = new URLSearchParams({ q: `${one.name} ${one.cardNumber}`, view: 'grid' });
  return `https://www.tcgplayer.com/search/pokemon/product?${search}`;
}

function gainRow(rank, key, from, to, pct, days) {
  const one = card(key);
  return {
    rank,
    cardId: one.cardId,
    name: one.name,
    setName: one.setName,
    cardNumber: one.cardNumber,
    path: cardPath(one),
    image: one.image,
    chip: { pct, direction: 'up', tone: 'gain' },
    // Prices are invented for the shape; the days the window spans are not.
    gain: { from, to, unit: 'PKN', fromDay: GAIN_META[days].from, toDay: DAY, observations: days + 1 },
  };
}

function spreadRow([rank, key, buy, sell, pct, linked]) {
  const one = card(key);
  return {
    rank,
    cardId: one.cardId,
    name: one.name,
    setName: one.setName,
    cardNumber: one.cardNumber,
    path: cardPath(one),
    image: one.image,
    chip: { pct, direction: 'up', tone: 'spread' },
    buy: {
      market: 'cardmarket',
      currency: 'EUR',
      amount: buy,
      metric: 'lowest_offer',
      offers: 6,
      asOf: '2026-12-24',
      url: linked ? cardmarketUrl(one) : '',
    },
    sell: {
      market: 'tcgplayer',
      currency: 'USD',
      amount: sell,
      metric: 'market',
      offers: null,
      asOf: '2026-12-23',
      url: linked ? tcgplayerUrl(one) : '',
    },
    spread: { pct, unit: 'EUR', direction: 'cardmarket→tcgplayer' },
    link: `/it/card/${one.cardId}-${slugify(one.name)}`,
  };
}

function gainBlock(days) {
  const wanted = GAIN_PERIODS[days] ? days : 30;
  const rows = GAIN_PERIODS[wanted];
  return {
    v: 1,
    variant: 'price-gain',
    basis: 'daily lowest listed ask, PKN',
    header: { title: 'Biggest gains', lang: 'en', window: GAIN_META[wanted].window },
    windows: [1, 7, 30],
    query: { tool: 'price_gainers', days: wanted, direction: 'desc', limit: 10, subject: '' },
    fx: { eurUsd: 1.163, asOf: '2026-12-24' },
    currencyMode: 'reader',
    total: rows.length,
    rows: rows.map(([rank, key, from, to, pct]) => gainRow(rank, key, from, to, pct, wanted)),
    footnote: { id: 'gain-basis', lang: 'en', text: 'Lowest asks, not confirmed sales' },
  };
}

const SPREAD_BLOCK = {
  v: 1,
  variant: 'spread',
  basis: 'cardmarket_lowest_offer → tcgplayer_market',
  header: { title: 'Cardmarket EN · NM → TCGplayer', lang: 'it', window: 'ultimi 7 giorni' },
  fx: { eurUsd: 1.163, asOf: '2026-12-24' },
  currencyMode: 'market-native',
  total: SPREAD_ROWS.length,
  rows: SPREAD_ROWS.map(spreadRow),
  footnote: {
    id: 'spread-disclaimer',
    lang: 'it',
    text: 'Non è un guadagno: commissioni, spedizione, lingua e condizione possono azzerarlo.',
  },
};

function ask(text, at) {
  return { id: `user-preview-${at}`, role: 'user', mine: true, text, cards: [], listings: [], images: [], source: '', metadata: null, turnId: `t${at}`, createdAt: `2026-12-25T09:0${at}:00.000Z` };
}

function answer(text, list, at) {
  return {
    id: `poko-preview-${at}`,
    role: 'assistant',
    mine: false,
    text,
    cards: [],
    listings: [],
    images: [],
    source: 'assistant',
    metadata: {
      kind: 'ranked_list',
      provider: 'deepseek',
      model: 'deepseek-chat',
      elapsedMs: 4210,
      list,
    },
    turnId: `t${at}`,
    createdAt: `2026-12-25T09:0${at}:30.000Z`,
  };
}

/**
 * The preview's period answer: the same `{ ok, list }` body `fetchPokoList` resolves,
 * after a short wait, and without touching the network.
 */
function periodAnswer(days) {
  return new Promise((resolve) => {
    setTimeout(() => resolve({ ok: true, list: gainBlock(days) }), 420);
  });
}

export const POKO_PREVIEW_FIXTURES = {
  'list-gain': {
    locked: false,
    events: [ask('Which cards gained the most this month?', 0), answer('These ten gained the most since the start of the window.', gainBlock(30), 1)],
    periods: periodAnswer,
  },
  'list-spread': {
    locked: false,
    events: [ask('Quali carte hanno lo spread maggiore?', 0), answer('Ecco le dieci con lo spread più ampio tra i due mercati.', SPREAD_BLOCK, 1)],
  },
  locked: {
    locked: true,
    events: [
      ask('Are there any spreads left on Lost Thunder?', 0),
      {
        id: 'poko-preview-2',
        role: 'assistant',
        mine: false,
        text: 'Silver members get the full cross-market spread list, with the buy and sell side of every row. Upgrade and ask me again.',
        cards: [],
        listings: [],
        images: [],
        source: 'assistant',
        metadata: { kind: 'seller_notice', provider: 'poko', model: '', elapsedMs: 0 },
        turnId: 't2',
        createdAt: '2026-12-25T09:02:30.000Z',
      },
    ],
  },
};
