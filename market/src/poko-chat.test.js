import test from 'node:test';
import assert from 'node:assert/strict';
import {
  isCardTraderSyncPrompt,
  isPriceDropAlertPrompt,
  isSilverRefusal,
  normalizePokoEvent,
  pokoAccess,
  pokoAnswerMetadata,
  pokoAsk,
  pokoEventsSignature,
  pokoListBlock,
  pokoListGainLine,
  pokoListPeriods,
  pokoListQueryParams,
  pokoListSpreadLine,
  pokoListStoreUrl,
  pokoListWindows,
} from './poko-chat.js';

test('pokoAccess is signed-out before a session', () => {
  assert.equal(pokoAccess(), 'signed-out');
  assert.equal(pokoAccess({ signedIn: false, profileKnown: true, silver: true }), 'signed-out');
});

test('pokoAccess waits for the profile before it locks', () => {
  assert.equal(pokoAccess({ signedIn: true, profileKnown: false, silver: false }), 'unknown');
});

test('pokoAccess locks the assistant for a member without Silver', () => {
  assert.equal(pokoAccess({ signedIn: true, profileKnown: true, silver: false }), 'locked');
});

test('pokoAccess opens the assistant for a member with Silver', () => {
  assert.equal(pokoAccess({ signedIn: true, profileKnown: true, silver: true }), 'open');
});

test('pokoAsk answers like pokoAccess while no ask was refused', () => {
  assert.equal(pokoAsk(), 'signed-out');
  assert.equal(pokoAsk({ signedIn: true, profileKnown: false, silver: false }), 'unknown');
  assert.equal(pokoAsk({ signedIn: true, profileKnown: true, silver: false }), 'locked');
  assert.equal(pokoAsk({ signedIn: true, profileKnown: true, silver: true }), 'open');
});

test('a refused ask stays locked while the profile is unread', () => {
  assert.equal(
    pokoAsk({ signedIn: true, profileKnown: false, silver: false, refusedUid: 'u1', uid: 'u1' }),
    'locked',
  );
});

test('the refusal is read out of an error carrying a status and a body code', () => {
  assert.equal(isSilverRefusal({ status: 403, body: { code: 'silver_required' } }), true);
  assert.equal(isSilverRefusal({ status: 403, body: { code: 'signed_out' } }), false);
  assert.equal(isSilverRefusal({ status: 503, body: { code: 'silver_required' } }), false);
  assert.equal(isSilverRefusal({ status: 403 }), false);
  assert.equal(isSilverRefusal(undefined), false);
});

test('a refused ask retires with the account that heard it', () => {
  const refused = { refusedUid: 'u1' };
  // Another member signed in.
  assert.equal(pokoAsk({ ...refused, signedIn: true, profileKnown: false, silver: false, uid: 'u2' }), 'unknown');
  // The member signed out.
  assert.equal(pokoAsk({ ...refused, signedIn: false, profileKnown: false, silver: false, uid: '' }), 'signed-out');
  // The account reads Silver: asking is open again without a reload.
  assert.equal(pokoAsk({ ...refused, signedIn: true, profileKnown: true, silver: true, uid: 'u1' }), 'open');
});

test('normalizePokoEvent keeps the sync prompt metadata', () => {
  const metadata = {
    kind: 'cardtrader_sync_prompt',
    batchId: 'batch-1',
    truncated: false,
    productIds: ['ct-1', 'ct-2'],
    items: [{ ctProductId: 'ct-1', cardName: 'Pikachu', mismatchKind: 'ct_only' }],
  };
  const event = normalizePokoEvent({
    id: 'evt-1',
    role: 'assistant',
    text: 'Three CardTrader listings are not on Pokoin.',
    source: 'cardtrader_sync_prompt',
    metadata,
    createdAt: '2026-12-20T00:00:00Z',
  });
  assert.equal(event.source, 'cardtrader_sync_prompt');
  assert.deepEqual(event.metadata, metadata);
});

test('normalizePokoEvent drops metadata that is not an object', () => {
  assert.equal(normalizePokoEvent({ id: 'a', metadata: null }).metadata, null);
  assert.equal(normalizePokoEvent({ id: 'b', metadata: 'cardtrader_sync_prompt' }).metadata, null);
  assert.equal(normalizePokoEvent({ id: 'c' }).metadata, null);
});

test('pokoEventsSignature separates prompts by metadata kind and batch', () => {
  const base = { id: 'evt-1', role: 'assistant', text: 'sync review', source: 'cardtrader_sync_prompt' };
  const first = pokoEventsSignature([normalizePokoEvent({ ...base, metadata: { kind: 'cardtrader_sync_prompt', batchId: 'batch-1' } })]);
  const second = pokoEventsSignature([normalizePokoEvent({ ...base, metadata: { kind: 'cardtrader_sync_prompt', batchId: 'batch-2' } })]);
  const plain = pokoEventsSignature([normalizePokoEvent(base)]);
  assert.notEqual(first, second);
  assert.notEqual(first, plain);
  // The same prompt twice still fingerprints the same, so idle polls skip setState.
  assert.equal(
    first,
    pokoEventsSignature([normalizePokoEvent({ ...base, metadata: { kind: 'cardtrader_sync_prompt', batchId: 'batch-1' } })]),
  );
});

test('isCardTraderSyncPrompt matches the source or the metadata kind', () => {
  assert.equal(isCardTraderSyncPrompt({ source: 'cardtrader_sync_prompt' }), true);
  assert.equal(isCardTraderSyncPrompt({ metadata: { kind: 'cardtrader_sync_prompt' } }), true);
  assert.equal(isCardTraderSyncPrompt({ source: 'hermes', metadata: { kind: 'other' } }), false);
  assert.equal(isCardTraderSyncPrompt(null), false);
  assert.equal(isCardTraderSyncPrompt(undefined), false);
});
test('isPriceDropAlertPrompt matches the source or the metadata kind', () => {
  assert.equal(isPriceDropAlertPrompt({ source: 'price_drop_alert' }), true);
  assert.equal(isPriceDropAlertPrompt({ metadata: { kind: 'price_drop_alert' } }), true);
  assert.equal(isPriceDropAlertPrompt({ source: 'cardtrader_sync_prompt' }), false);
  assert.equal(isPriceDropAlertPrompt(null), false);
  assert.equal(isPriceDropAlertPrompt(undefined), false);
});

function listEvent(list) {
  return normalizePokoEvent({
    id: 'evt-list',
    role: 'assistant',
    text: 'These ten gained the most.',
    source: 'assistant',
    metadata: { kind: 'ranked_list', provider: 'deepseek', list },
  });
}

const GAIN_LIST = {
  v: 1,
  variant: 'price-gain',
  basis: 'daily lowest listed ask, PKN',
  header: { title: 'Biggest gains', lang: 'en', window: 'last 30 days' },
  total: 10,
  rows: [
    { rank: 1, cardId: '240467', name: 'Ampharos ex', setName: 'ex Starter Set', cardNumber: '007/021', chip: { pct: 254.4 }, gain: { from: 386, to: 1368, unit: 'PKN' } },
    { rank: 2, cardId: '118424', name: 'Arcanine ex', setName: 'Mirage Forest', cardNumber: '16/086', chip: { pct: 165.8 }, gain: { from: 48256, to: 128256, unit: 'PKN' } },
  ],
  footnote: { id: 'gain-basis', lang: 'en', text: 'Lowest asks, not confirmed sales' },
};

const SPREAD_LIST = {
  v: 1,
  variant: 'spread',
  basis: 'cardmarket_lowest_offer → tcgplayer_market',
  header: { title: 'Cardmarket EN · NM → TCGplayer', lang: 'it' },
  total: 10,
  rows: [
    {
      rank: 1,
      cardId: '240467',
      name: 'Ampharos ex',
      setName: 'ex Starter Set',
      cardNumber: '007/021',
      chip: { pct: 42.3 },
      buy: { market: 'cardmarket', currency: 'EUR', amount: 12.40 },
      sell: { market: 'tcgplayer', currency: 'USD', amount: 21.90 },
      link: '/it/card/240467-ampharos-ex',
    },
  ],
  footnote: { id: 'spread-disclaimer', lang: 'it', text: 'Non è un guadagno: commissioni e spedizione possono azzerarlo.' },
};

test('pokoListBlock reads a well-formed price-gain block', () => {
  const block = pokoListBlock(listEvent(GAIN_LIST));
  assert.equal(block.variant, 'price-gain');
  assert.equal(block.title, 'Biggest gains');
  assert.equal(block.window, 'last 30 days');
  assert.equal(block.footnote, 'Lowest asks, not confirmed sales');
  assert.equal(block.rows.length, 2);
  // A block that offers no windows is read once, and keeps its static window pill.
  assert.deepEqual(block.windows, []);
  assert.equal(block.query, null);
});

test('pokoListBlock reads a well-formed spread block and falls back to the basis for the pill', () => {
  const block = pokoListBlock(listEvent(SPREAD_LIST));
  assert.equal(block.variant, 'spread');
  assert.equal(block.title, 'Cardmarket EN · NM → TCGplayer');
  assert.equal(block.window, 'cardmarket_lowest_offer → tcgplayer_market');
});

test('pokoListBlock rejects anything it cannot draw, so the text bubble stands alone', () => {
  assert.equal(pokoListBlock(listEvent({ ...GAIN_LIST, v: 2 })), null);
  assert.equal(pokoListBlock(listEvent({ ...GAIN_LIST, rows: [] })), null);
  assert.equal(pokoListBlock(listEvent({ ...GAIN_LIST, rows: [{ rank: 1, cardId: '240467' }] })), null);
  assert.equal(pokoListBlock(listEvent({ ...GAIN_LIST, variant: 'sold-volume' })), null);
  assert.equal(pokoListBlock(listEvent(null)), null);
  assert.equal(pokoListBlock({ metadata: { kind: 'price_drop_alert', list: GAIN_LIST } }), null);
  assert.equal(pokoListBlock(undefined), null);
});

test('pokoEventsSignature changes when the block rows change', () => {
  const before = pokoEventsSignature([listEvent(GAIN_LIST)]);
  const renamed = pokoEventsSignature([listEvent({
    ...GAIN_LIST,
    rows: [{ ...GAIN_LIST.rows[0], name: 'Ampharos ex (alt art)' }, GAIN_LIST.rows[1]],
  })]);
  const dropped = pokoEventsSignature([listEvent({ ...GAIN_LIST, rows: [GAIN_LIST.rows[0]] })]);
  const renumbered = pokoEventsSignature([listEvent({
    ...GAIN_LIST,
    rows: [{ ...GAIN_LIST.rows[0], cardId: '999999' }, GAIN_LIST.rows[1]],
  })]);
  assert.notEqual(before, renamed);
  assert.notEqual(before, dropped);
  assert.notEqual(before, renumbered);
  assert.equal(before, pokoEventsSignature([listEvent(GAIN_LIST)]));
});

test('pokoAnswerMetadata carries the block onto the row a send builds', () => {
  assert.deepEqual(pokoAnswerMetadata({ reply: 'x', list: GAIN_LIST }), { kind: 'ranked_list', list: GAIN_LIST });
  assert.deepEqual(pokoAnswerMetadata({ metadata: { provider: 'deepseek', list: SPREAD_LIST } }), {
    provider: 'deepseek',
    kind: 'ranked_list',
    list: SPREAD_LIST,
  });
  assert.equal(pokoAnswerMetadata({ reply: 'x', cards: [] }), null);
});

test('pokoListGainLine shows PKN amounts in the viewer currency, or in PKN', () => {
  assert.deepEqual(pokoListGainLine({ from: 386, to: 1368 }, { currency: 'EUR' }), { from: '€1.93', to: '€6.84' });
  // The site peg: 1 PKN = 0.005 EUR, DKK = EUR × 7.5 (market/src/pkn.js:5-6). A list row keeps
  // two decimals, so the DKK amount reads 51.30 where the site's own formatter prints 51.3.
  assert.deepEqual(pokoListGainLine({ from: 386, to: 1368 }, { currency: 'DKK' }), {
    from: '14.48 DKK',
    to: '51.30 DKK',
  });
  assert.deepEqual(pokoListGainLine({ from: 386, to: 1368 }, { currency: 'EUR', preferPkn: true }), {
    from: '386 PKN',
    to: '1368 PKN',
  });
  // D000014: PKN digits never take a thousands separator.
  assert.deepEqual(pokoListGainLine({ from: 2642, to: 12642 }, { currency: 'USD', preferPkn: true }), {
    from: '2642 PKN',
    to: '12642 PKN',
  });
  // A country that has not resolved yet reads the same PKN digits, not a guessed currency.
  assert.deepEqual(pokoListGainLine({ from: 386, to: 1368 }, { currency: '' }), { from: '386 PKN', to: '1368 PKN' });
  assert.deepEqual(pokoListGainLine({ from: 386 }, { currency: 'EUR' }), { from: '€1.93', to: '' });
  assert.deepEqual(pokoListGainLine(null, { currency: 'EUR' }), { from: '', to: '' });
});

test('pokoListSpreadLine keeps each side in its own market currency', () => {
  // Two decimals, as the design writes them: €12.40 and $21.90, never €12.4.
  assert.deepEqual(
    pokoListSpreadLine(
      { market: 'cardmarket', currency: 'EUR', amount: 12.40 },
      { market: 'tcgplayer', currency: 'USD', amount: 21.90 },
    ),
    { buy: 'CM €12.40', sell: 'TCG $21.90' },
  );
  // No sell side in the block: the row prints the buy price alone.
  assert.deepEqual(
    pokoListSpreadLine({ market: 'cardmarket_lowest_offer', currency: 'EUR', amount: 12.52 }, null),
    { buy: 'CM €12.52', sell: '' },
  );
  assert.deepEqual(
    pokoListSpreadLine({ market: 'pokoin', currency: 'DKK', amount: 14.48 }, { market: 'cardtrader', currency: 'EUR', amount: 1.9 }),
    { buy: 'PK 14.48 DKK', sell: 'CT €1.90' },
  );
  assert.deepEqual(pokoListSpreadLine(null, null), { buy: '', sell: '' });
});

/** What the server says an answer was measured over, and what it took to make it. */
const PERIOD_QUERY = { tool: 'price_gainers', days: 30, direction: 'desc', limit: 10, subject: 'Ampharos' };

function reloadableList(over = {}) {
  return listEvent({ ...GAIN_LIST, windows: [1, 7, 30], query: PERIOD_QUERY, ...over });
}

test('pokoListWindows names only the periods the web can label, in its own order', () => {
  assert.deepEqual(pokoListWindows([30, 1, 7]), [1, 7, 30]);
  // 90 is a period the header has no label for: it is not offered.
  assert.deepEqual(pokoListWindows([7, 30, 90]), [7, 30]);
  assert.deepEqual(pokoListWindows([]), []);
  assert.deepEqual(pokoListWindows('1,7,30'), []);
  assert.deepEqual(pokoListWindows(undefined), []);
});

test('pokoListBlock keeps the windows and the query of a reloadable answer', () => {
  const block = pokoListBlock(reloadableList());
  assert.deepEqual(block.windows, [1, 7, 30]);
  assert.deepEqual(block.query, PERIOD_QUERY);
});

test('pokoListPeriods offers every window and selects the period the answer states', () => {
  const options = pokoListPeriods(pokoListBlock(reloadableList()));
  assert.deepEqual(options.map((row) => row.label), ['1D', '7D', '1M']);
  assert.deepEqual(options.map((row) => row.days), [1, 7, 30]);
  assert.equal(options.filter((row) => row.selected).length, 1);
  assert.equal(options.find((row) => row.selected).days, 30);
});

test('pokoListPeriods skips a window the web cannot name', () => {
  const options = pokoListPeriods(pokoListBlock(reloadableList({
    windows: [7, 30, 90],
    query: { ...PERIOD_QUERY, days: 7 },
  })));
  assert.deepEqual(options.map((row) => row.days), [7, 30]);
  assert.deepEqual(options.map((row) => row.label), ['7D', '1M']);
  assert.equal(options.find((row) => row.selected).days, 7);
});

test('pokoListPeriods has no options for a block that cannot be reloaded', () => {
  assert.deepEqual(pokoListPeriods(pokoListBlock(listEvent(GAIN_LIST))), []);
  assert.deepEqual(pokoListPeriods(pokoListBlock(listEvent({ ...GAIN_LIST, windows: [90] }))), []);
  assert.deepEqual(pokoListPeriods(null), []);
});

test('pokoListPeriods selects nothing when the answer is not one of its own windows', () => {
  const options = pokoListPeriods(pokoListBlock(reloadableList({ query: { ...PERIOD_QUERY, days: 90 } })));
  assert.equal(options.length, 3);
  assert.equal(options.some((row) => row.selected), false);
});

test('pokoListQueryParams sends the fields the server names and none other', () => {
  const block = pokoListBlock(reloadableList({
    query: { ...PERIOD_QUERY, days: 1, price_source: 'cardmarket', rows: 10, note: 'ignore me' },
  }));
  assert.deepEqual(pokoListQueryParams(block, 7), {
    tool: 'price_gainers',
    direction: 'desc',
    subject: 'Ampharos',
    limit: '10',
    days: '7',
  });
});

test('pokoListQueryParams keeps days inside what the block offers', () => {
  const block = pokoListBlock(reloadableList({ windows: [7, 30, 90] }));
  assert.equal(pokoListQueryParams(block, 7).days, '7');
  // A period outside the offer loads the nearest one the block named.
  assert.equal(pokoListQueryParams(block, 90).days, '30');
  assert.equal(pokoListQueryParams(block, 45).days, '30');
  // No period asked for: the answer's own.
  assert.equal(pokoListQueryParams(block).days, '30');
});

test('pokoListQueryParams clamps what it passes through and drops a snapshot', () => {
  const block = pokoListBlock(reloadableList({
    query: { tool: 'price_gainers', days: 7, limit: 5000, subject: 'x'.repeat(300) },
  }));
  const params = pokoListQueryParams(block, 1);
  assert.equal(params.limit, '100');
  assert.equal(params.subject.length, 200);
  assert.equal(params.days, '1');
  // A block with no windows is read once: there is nothing to ask for.
  assert.deepEqual(pokoListQueryParams(pokoListBlock(listEvent(GAIN_LIST)), 7), {});
});

test('pokoListStoreUrl links a store on its own host', () => {
  const market = 'https://www.cardmarket.com/en/Pokemon/Products/Search?searchString=Ampharos+ex';
  assert.equal(pokoListStoreUrl(market), market);
  assert.equal(pokoListStoreUrl('https://cardmarket.com/en/Pokemon'), 'https://cardmarket.com/en/Pokemon');
  assert.equal(pokoListStoreUrl('https://www.tcgplayer.com/product/261069'), 'https://www.tcgplayer.com/product/261069');
  assert.equal(pokoListStoreUrl('  https://cardtrader.com/en/cards/237491  '), 'https://cardtrader.com/en/cards/237491');
});

test('pokoListStoreUrl refuses every address that is not a store page', () => {
  assert.equal(pokoListStoreUrl('http://www.cardmarket.com/en/Pokemon'), '');
  assert.equal(pokoListStoreUrl('javascript:alert(1)'), '');
  assert.equal(pokoListStoreUrl('data:text/html,hello'), '');
  assert.equal(pokoListStoreUrl('//www.cardmarket.com/en/Pokemon'), '');
  assert.equal(pokoListStoreUrl('www.cardmarket.com/en/Pokemon'), '');
  // A host that only starts like a store.
  assert.equal(pokoListStoreUrl('https://cardmarket.com.example.org/en'), '');
  assert.equal(pokoListStoreUrl('https://eviltcgplayer.com/product/1'), '');
  // A port or credentials ride along with the address, so they are not the store's page.
  assert.equal(pokoListStoreUrl('https://www.cardmarket.com:8443/en'), '');
  assert.equal(pokoListStoreUrl('https://seller@www.cardmarket.com/en'), '');
  assert.equal(pokoListStoreUrl('https://www.cardtrader.com:443@evil.com/en'), '');
  assert.equal(pokoListStoreUrl(''), '');
  assert.equal(pokoListStoreUrl(null), '');
  assert.equal(pokoListStoreUrl(undefined), '');
});
