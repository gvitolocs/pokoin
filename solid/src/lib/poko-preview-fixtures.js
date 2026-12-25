/**
 * Fixture threads for `?pokoPreview` on /messages (dev and localhost only).
 * Imported lazily, so none of it reaches the production bundle path.
 * Shapes follow ANALYSIS-C029 P1: the block lives at `metadata.list` under
 * `metadata.kind === 'ranked_list'`, gain amounts in PKN, spread amounts in each
 * market's own currency.
 */

const DAY = '2026-12-25';

const GAIN_CARDS = [
  ['240467', 'Ampharos ex', 'ex Starter Set: Fuecoco & Ampharos ex', '007/021', 386, 1368, 254.4],
  ['118424', 'Arcanine ex', 'Mirage Forest', '16/086', 48256, 128256, 165.8],
  ['186045', 'Armaldo ex', 'ADV Promos', '013/ADV-P', 1236, 2704, 118.8],
  ['173808', 'Alolan Ninetales GX', 'Lost Thunder', '205/214', 1416, 2852, 101.4],
  ['127540', 'Azelf LV.X', 'Legends Awakened', '140/146', 1880, 3580, 90.4],
  ['214550', 'Base Set Charizard', 'Base Set', '4/102', 214000, 384000, 79.4],
  ['160518', 'Umbreon VMAX', 'Evolving Skies', '215/203', 42600, 71900, 68.8],
  ['198861', 'Rayquaza VMAX', 'Evolving Skies', '218/203', 28300, 44100, 55.8],
  ['145479', 'Giratina V', 'Lost Origin', '79/86', 3320, 4960, 49.4],
  ['205614', 'Iono', 'Stellar Crown', '173/164', 6740, 9660, 43.3],
];

const SPREAD_CARDS = [
  ['240467', 'Ampharos ex', 'ex Starter Set: Fuecoco & Ampharos ex', '007/021', 12.4, 'EUR', 21.9, 'USD', 42.3],
  ['186045', 'Armaldo ex', 'ADV Promos', '013/ADV-P', 6.18, 'EUR', 11.4, 'USD', 58.2],
  ['173808', 'Alolan Ninetales GX', 'Lost Thunder', '205/214', 7.08, 'EUR', 12.9, 'USD', 55.3],
  ['127540', 'Azelf LV.X', 'Legends Awakened', '140/146', 9.4, 'EUR', 16.8, 'USD', 51.7],
  ['160518', 'Umbreon VMAX alt art', 'Evolving Skies', '216/203', 412.0, 'EUR', 690.0, 'USD', 46.8],
  ['198861', 'Rayquaza VMAX alt art', 'Evolving Skies', '219/203', 268.0, 'EUR', 431.0, 'USD', 42.9],
  ['118424', 'Arcanine ex', 'Mirage Forest', '16/086', 241.28, 'EUR', 372.0, 'USD', 36.5],
  ['145479', 'Giratina V alt art', 'Lost Origin', '80/86', 28.4, 'EUR', 41.2, 'USD', 30.8],
  ['205614', 'Iono', 'Stellar Crown', '173/164', 62.0, 'EUR', 87.5, 'USD', 28.5],
  ['214550', 'Base Set Charizard', 'Base Set', '4/102', 18400.0, 'EUR', 24300.0, 'USD', 22.2],
];

function slugify(name) {
  return name.toLowerCase().replace(/[^a-z0-9]+/g, '-');
}

function gainRow(rank, [cardId, name, setName, cardNumber, from, to, pct]) {
  return {
    rank,
    cardId,
    name,
    setName,
    cardNumber,
    path: `/card/${cardId}-${slugify(name)}`,
    image: '',
    chip: { pct, direction: 'up', tone: 'gain' },
    gain: { from, to, unit: 'PKN', fromDay: '2026-11-25', toDay: DAY, observations: 24 },
  };
}

function spreadRow(rank, [cardId, name, setName, cardNumber, buy, buyCurrency, sell, sellCurrency, pct]) {
  const slug = slugify(name);
  return {
    rank,
    cardId,
    name,
    setName,
    cardNumber,
    path: `/card/${cardId}-${slug}`,
    image: '',
    chip: { pct, direction: 'up', tone: 'spread' },
    buy: { market: 'cardmarket', currency: buyCurrency, amount: buy, metric: 'lowest_offer', offers: 6, asOf: '2026-12-24' },
    sell: { market: 'tcgplayer', currency: sellCurrency, amount: sell, metric: 'market', offers: null, asOf: '2026-12-23' },
    spread: { pct, unit: 'EUR', direction: 'cardmarket→tcgplayer' },
    link: `/it/card/${cardId}-${slug}`,
  };
}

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
      list: { v: 1, total: 10, ...list },
    },
    turnId: `t${at}`,
    createdAt: `2026-12-25T09:0${at}:30.000Z`,
  };
}

const GAIN_FIXTURE = answer('These ten gained the most since the start of the window.', {
  variant: 'price-gain',
  basis: 'daily lowest listed ask, PKN',
  header: { title: 'Biggest gains', lang: 'en', window: 'last 30 days' },
  fx: { eurUsd: 1.163, asOf: '2026-12-24' },
  currencyMode: 'reader',
  rows: GAIN_CARDS.map((card, index) => gainRow(index + 1, card)),
  footnote: { id: 'gain-basis', lang: 'en', text: 'Lowest asks, not confirmed sales' },
}, 1);

const SPREAD_FIXTURE = answer('Ecco le dieci con lo spread più ampio tra i due mercati.', {
  variant: 'spread',
  basis: 'cardmarket_lowest_offer → tcgplayer_market',
  header: { title: 'Cardmarket EN · NM → TCGplayer', lang: 'it', window: 'ultimi 7 giorni' },
  fx: { eurUsd: 1.163, asOf: '2026-12-24' },
  currencyMode: 'market-native',
  rows: SPREAD_CARDS.map((card, index) => spreadRow(index + 1, card)),
  footnote: {
    id: 'spread-disclaimer',
    lang: 'it',
    text: 'Non è un guadagno: commissioni, spedizione, lingua e condizione possono azzerarlo.',
  },
}, 1);

export const POKO_PREVIEW_FIXTURES = {
  'list-gain': { locked: false, events: [ask('Which cards gained the most this month?', 0), GAIN_FIXTURE] },
  'list-spread': { locked: false, events: [ask('Quali carte hanno lo spread maggiore?', 0), SPREAD_FIXTURE] },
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
