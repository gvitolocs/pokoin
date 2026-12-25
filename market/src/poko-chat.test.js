import test from 'node:test';
import assert from 'node:assert/strict';
import { formatLocal } from './pricer.js';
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
  pokoListChip,
  pokoListGainLine,
  pokoListPeriods,
  pokoListQueryParams,
  pokoListRowTarget,
  pokoListSitePath,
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
      link: '/marketplace/it/cards/240467/ampharos-ex',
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

test('pokoListSitePath follows a block path only where this site answers', () => {
  assert.equal(pokoListSitePath('/marketplace/en/cards/240467'), '/marketplace/en/cards/240467');
  assert.equal(pokoListSitePath('/marketplace/it/cards/240467/ampharos-ex-007-021'), '/marketplace/it/cards/240467/ampharos-ex-007-021');
  // None of these is a path of this site: the row falls back to the desk built from its id.
  assert.equal(pokoListSitePath('https://evil.example/p'), '');
  assert.equal(pokoListSitePath('//evil.example/p'), '');
  assert.equal(pokoListSitePath('/\\evil.example'), '');
  assert.equal(pokoListSitePath('javascript:alert(1)'), '');
  // A route the SPA does not have, and text that is not a string at all.
  assert.equal(pokoListSitePath('/it/card/240467-ampharos-ex'), '');
  assert.equal(pokoListSitePath('/marketplace/en/cards/1\t#x'), '');
  assert.equal(pokoListSitePath({ path: '/marketplace/en/cards/1' }), '');
  assert.equal(pokoListSitePath(''), '');
  // Past the room a path has on the page it is not a path worth following.
  assert.equal(pokoListSitePath(`/marketplace/${'x'.repeat(300)}`), '');
});

test('pokoListRowTarget links a row to the desk of its own card id', () => {
  assert.equal(pokoListRowTarget({ cardId: '240467' }), '/marketplace/en/cards/240467');
  assert.equal(pokoListRowTarget({ cardId: '240467' }, { language: 'it' }), '/marketplace/it/cards/240467');
  // The block's path is a hint about the slug, never about which card: the id rewrites it.
  assert.equal(
    pokoListRowTarget({ cardId: '240467', link: '/marketplace/en/cards/999999/other-card' }),
    '/marketplace/en/cards/240467/other-card',
  );
  for (const hostile of ['https://evil.example/p', '//evil.example/p', '/\\evil.example', 'javascript:alert(1)']) {
    assert.equal(pokoListRowTarget({ cardId: '240467', link: hostile }), '/marketplace/en/cards/240467');
    // No id to build a desk from either: the row gets no link.
    assert.equal(pokoListRowTarget({ link: hostile }), '');
  }
  assert.equal(pokoListRowTarget({ cardId: '240467', path: 'https://evil.example/p' }), '/marketplace/en/cards/240467');
  assert.equal(pokoListRowTarget({}), '');
  assert.equal(pokoListRowTarget({ cardId: 'not-a-card' }), '');
  assert.equal(pokoListRowTarget(null), '');
});

test('pokoListBlock hands back its own rows and never the objects of the block', () => {
  const source = {
    rank: 1,
    cardId: '240467',
    name: 'Ampharos ex',
    setName: 'ex Starter Set',
    cardNumber: '007/021',
    image: 'https://evil.example/see-me',
    path: '//evil.example/card',
    link: '/marketplace/en/cards/240467/ampharos-ex',
    chip: { pct: 42.3 },
    buy: { market: 'cardmarket', currency: 'EUR', amount: 12.4, url: 'javascript:alert(1)' },
    sell: { market: 'tcgplayer', currency: 'USD', amount: 21.9, url: 'https://www.tcgplayer.com/product/1' },
  };
  const block = pokoListBlock(listEvent({ ...SPREAD_LIST, rows: [source] }));
  assert.notEqual(block.rows[0], source);
  assert.notEqual(block.rows, SPREAD_LIST.rows);
  const row = block.rows[0];
  // A picture address the block sends is not an address the page loads: scans come from
  // the catalog by id, so the cleaned row carries none.
  assert.equal(row.image, undefined);
  // The store address that is not a store is gone; the one that is stays.
  assert.equal(row.buy.url, '');
  assert.equal(row.sell.url, 'https://www.tcgplayer.com/product/1');
  assert.equal(row.path, undefined);
  assert.equal(row.link, '/marketplace/en/cards/240467/ampharos-ex');
  // What the page drew cannot be moved from under it by the answer that made it.
  source.name = 'Rewritten after the block was read';
  source.sell.url = 'https://evil.example/now';
  assert.equal(row.name, 'Ampharos ex');
  assert.equal(row.sell.url, 'https://www.tcgplayer.com/product/1');
});

test('pokoListBlock cuts the text of the block to what the card has room for', () => {
  const block = pokoListBlock(listEvent({
    ...GAIN_LIST,
    header: { title: 'T'.repeat(400), window: { label: 'last 30 days' } },
    footnote: { text: 'F'.repeat(400) },
    rows: [{
      rank: 1,
      cardId: '240467',
      name: { en: 'Ampharos ex' },
      gain: { from: 386, to: 1368, unit: 'PKN' },
    }, {
      name: 'Arcanine ex',
      rank: 1000,
      cardId: '280856',
      setName: 'S'.repeat(400),
      cardNumber: '9'.repeat(80),
      gain: { from: 48256, to: 128256, unit: 'PKN' },
    }, {
      name: 'Row without a rank or a price',
      gain: { from: 0, to: -5, unit: 'PKN' },
    }, {
      name: 'N'.repeat(400),
      gain: { from: 100, to: 200, unit: 'PKN' },
    }],
  }));
  // An object is not a name: the row it was on is not drawn, and no cell reads
  // "[object Object]".
  assert.equal(block.rows.length, 3);
  assert.equal(block.rows.map((row) => row.name).includes('[object Object]'), false);
  assert.equal(block.title.length, 80);
  assert.equal(block.footnote.length, 200);
  // The window the block cannot state is no window: the pill has nothing to show.
  assert.equal(block.window, 'daily lowest listed ask, PKN');
  assert.equal(block.rows[0].setName.length, 120);
  assert.equal(block.rows[0].cardNumber.length, 24);
  assert.equal(block.rows[2].name.length, 120);
  // A rank that is not a place in the list becomes the place the row ends up in.
  assert.equal(block.rows[0].rank, 1);
  assert.equal(block.rows[1].rank, 2);
  assert.equal(block.rows[1].cardId, '');
  // Amounts that are not prices leave the row with no value line.
  assert.equal(block.rows[1].gain, null);
});

test('pokoListBlock draws twenty rows at most, whatever the block carries', () => {
  const rows = Array.from({ length: 34 }, (unused, index) => ({
    rank: index + 1,
    cardId: String(240000 + index),
    name: `Card ${index + 1}`,
    gain: { from: 100 + index, to: 200 + index, unit: 'PKN' },
  }));
  const block = pokoListBlock(listEvent({ ...GAIN_LIST, total: 34, rows }));
  assert.equal(block.rows.length, 20);
  assert.equal(block.total, 20);
});

test('pokoListBlock rejects a gain block whose prices are not PKN', () => {
  const other = { ...GAIN_LIST, rows: [{ ...GAIN_LIST.rows[0], gain: { from: 3.86, to: 13.68, unit: 'EUR' } }, GAIN_LIST.rows[1]] };
  assert.equal(pokoListBlock(listEvent(other)), null);
  // A unit the block does not state is still the PKN the list is built on.
  const unstated = { ...GAIN_LIST, rows: [{ rank: 1, cardId: '240467', name: 'Ampharos ex', gain: { from: 386, to: 1368 } }] };
  assert.equal(pokoListBlock(listEvent(unstated)).rows[0].gain.unit, 'PKN');
});

test('pokoListSide prints the amount alone when it cannot name the market or the currency', () => {
  const known = pokoListSpreadLine(
    { market: 'cardmarket', currency: 'EUR', amount: 12.4 },
    { market: 'tcgplayer', currency: 'USD', amount: 21.9 },
  );
  assert.deepEqual(known, { buy: 'CM €12.40', sell: 'TCG $21.90' });
  // A market the list has no name for prints no name; a currency that is not three
  // capital letters prints no mark.
  const plain = pokoListSpreadLine(
    { market: 'lowess', currency: 'euro', amount: 12.4 },
    { market: 'cardtrader', currency: 'PLN', amount: 53.1 },
  );
  assert.deepEqual(plain, { buy: '12.40', sell: 'CT 53.10 PLN' });
  // An amount that is not a price leaves the side out of the row entirely.
  assert.deepEqual(pokoListSpreadLine({ market: 'cardmarket', currency: 'EUR', amount: 'x' }, null), { buy: '', sell: '' });
  assert.deepEqual(pokoListSpreadLine({ market: 'cardmarket', currency: 'EUR', amount: 0 }, null), { buy: '', sell: '' });
});

test('the list money is the site money, printed by the shared formatter', () => {
  assert.equal(
    pokoListSpreadLine({ market: 'cardmarket', currency: 'EUR', amount: 12.4 }, null).buy,
    `CM ${formatLocal(12.4, { code: 'EUR' })}`,
  );
  // Rounded where the site rounds it: 14.475 DKK reads 14.48.
  assert.equal(
    pokoListSpreadLine({ market: 'pokoin', currency: 'DKK', amount: 14.475 }, null).buy,
    `PK ${formatLocal(14.475, { code: 'DKK' })}`,
  );
  assert.equal(
    pokoListSpreadLine(null, { market: 'tcgplayer', currency: 'USD', amount: 21.9 }).sell,
    `TCG ${formatLocal(21.9, { code: 'USD' })}`,
  );
  // The gain row converts at the peg and then prints through the same formatter.
  assert.equal(
    pokoListGainLine({ from: 386, to: 1368 }, { currency: 'EUR' }).from,
    formatLocal(1.93, { code: 'EUR' }),
  );
  // A currency the peg has no rate for is no price, not euros with someone else's sign.
  assert.deepEqual(pokoListGainLine({ from: 386, to: 1368 }, { currency: 'GBP' }), { from: '', to: '' });
});

test('pokoListChip points the way the block says and signs the number to match', () => {
  assert.deepEqual(pokoListChip({ pct: 165.8, direction: 'up' }), { down: false, label: '+165.8%' });
  // The block's own word is the direction, even when the number came back the other way.
  assert.deepEqual(pokoListChip({ pct: 42.3, direction: 'down' }), { down: true, label: '-42.3%' });
  assert.deepEqual(pokoListChip({ pct: -4.2 }), { down: true, label: '-4.2%' });
  // A fall is never drawn as a rise, whatever the block called it.
  assert.deepEqual(pokoListChip({ pct: -7.5, direction: 'up' }), { down: true, label: '-7.5%' });
  assert.deepEqual(pokoListChip({ pct: 0 }), { down: false, label: '0.0%' });
  assert.equal(pokoListChip({ pct: 'x' }), null);
  assert.equal(pokoListChip(null), null);
});

test('pokoListBlock totals the rows the foot can actually state', () => {
  const rows = [
    { rank: 1, cardId: '1', name: 'One', gain: { from: 10, to: 20, unit: 'PKN' } },
    { rank: 2, cardId: '2', name: 'Two', gain: { from: 10, to: 20, unit: 'PKN' } },
  ];
  // The block's own count, when it can cover the rows it carried.
  assert.equal(pokoListBlock(listEvent({ ...GAIN_LIST, total: 10, rows })).total, 10);
  // A count below the rows on the page, or not a count at all, is no count.
  assert.equal(pokoListBlock(listEvent({ ...GAIN_LIST, total: 1, rows })).total, 2);
  assert.equal(pokoListBlock(listEvent({ ...GAIN_LIST, total: 'many', rows })).total, 2);
  assert.equal(pokoListBlock(listEvent({ ...GAIN_LIST, total: 2.5, rows })).total, 2);
  // A block that states no count at all: the rows the card has.
  assert.equal(pokoListBlock(listEvent({ ...GAIN_LIST, total: undefined, rows })).total, 2);
});

test('pokoAnswerMetadata keeps the kind an answer carries', () => {
  assert.deepEqual(pokoAnswerMetadata({ metadata: { kind: 'price_drop_alert' }, list: GAIN_LIST }), {
    kind: 'price_drop_alert',
    list: GAIN_LIST,
  });
  // A block the web cannot draw is not called a list, and the row is left as it was.
  assert.equal(pokoAnswerMetadata({ list: { v: 99, rows: [{ name: 'x' }] } }), null);
  assert.deepEqual(pokoAnswerMetadata({ metadata: { provider: 'poko' }, list: { v: 99, rows: [{ name: 'x' }] } }), {
    provider: 'poko',
  });
  assert.equal(pokoListBlock({ metadata: pokoAnswerMetadata({ list: GAIN_LIST }) }).variant, 'price-gain');
});

test('the list moves an event signature with every field the card draws', () => {
  const withRow = (patch) => pokoEventsSignature([listEvent({
    ...GAIN_LIST,
    rows: [{ ...GAIN_LIST.rows[0], ...patch }, GAIN_LIST.rows[1]],
  })]);
  const base = pokoEventsSignature([listEvent(GAIN_LIST)]);
  assert.notEqual(base, withRow({ rank: 7 }));
  assert.notEqual(base, withRow({ gain: { from: 387, to: 1368, unit: 'PKN' } }));
  assert.notEqual(base, withRow({ gain: { from: 386, to: 1369, unit: 'PKN' } }));
  assert.notEqual(base, withRow({ chip: { pct: 254.4, direction: 'down' } }));
  assert.notEqual(base, pokoEventsSignature([listEvent({ ...GAIN_LIST, header: { ...GAIN_LIST.header, title: 'Biggest rises' } })]));
  assert.notEqual(base, pokoEventsSignature([listEvent({ ...GAIN_LIST, header: { ...GAIN_LIST.header, window: 'last 7 days' } })]));
  assert.notEqual(base, pokoEventsSignature([listEvent({ ...GAIN_LIST, footnote: { text: 'Sales, not asks' } })]));

  const side = (patch) => {
    const row = SPREAD_LIST.rows[0];
    return pokoEventsSignature([listEvent({
      ...SPREAD_LIST,
      rows: [{ ...row, buy: { ...row.buy, ...patch } }],
    })]);
  };
  const spread = pokoEventsSignature([listEvent(SPREAD_LIST)]);
  assert.notEqual(spread, side({ amount: 12.41 }));
  assert.notEqual(spread, side({ currency: 'USD' }));
  assert.notEqual(spread, side({ url: 'https://www.cardmarket.com/en/Pokemon/Products/Search?searchString=Ampharos+ex' }));
  assert.notEqual(spread, pokoEventsSignature([listEvent({
    ...SPREAD_LIST,
    rows: [{ ...SPREAD_LIST.rows[0], cardNumber: '008/021' }],
  })]));
});
