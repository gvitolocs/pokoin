import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  applyBulkEditedRows,
  applyEditedRow,
  buildBulkEditPatch,
  bulkEditSummaryLine,
  bulkEditTargets,
  bulkFailureLine,
  bulkPatchChunkSize,
  cardFromInventoryRow,
  cardtraderBulkLine,
  cardtraderLinked,
  cardtraderWarning,
  CUSTOM_PRICING,
  drawerChipSplit,
  dropsUnsavedEdits,
  editListingBody,
  identityFromInventoryRow,
  listingAskProblem,
  listingCreateBody,
  listingFormEdited,
  listingFormState,
  LISTING_MAX_COPIES,
  listingPresets,
  listingRowNode,
  listingSaveOutcome,
  offerFromInventoryRow,
  ownPriceChoice,
  patchCarriesPrice,
  pricingAnswerCounts,
  pricingDryRunBody,
  pricingDryRunPrice,
  pricingEntryChosen,
  pricingFieldPkn,
  pricingGroupOf,
  pricingMenuEntries,
  pricingMenuLabel,
  pricingSavePlan,
  removeListingRow,
  rowEditorReset,
  selectionFieldSummary,
} from './listing-row-edit.js';

const CARRIED = [
  'altered', 'cardId', 'certificationId', 'condition', 'createdAt', 'firstEdition', 'foilState', 'grade',
  'gradingCompany', 'id', 'language', 'location', 'photoUrls', 'pricePkn', 'quantityAvailable',
  'reverse', 'sealed', 'sellerComment', 'sellerUid', 'shippingAvailable', 'signed', 'source',
  'sourceListingId', 'status', 'graded',
].sort();

test('a board row becomes one camelCase offer, in either spelling', () => {
  const camel = {
    id: 'l-1',
    cardId: '222410',
    pricePkn: 420,
    quantityAvailable: 2,
    condition: 'NM',
    language: 'EN',
    foilState: 'reverse',
    reverse: true,
    firstEdition: false,
    signed: true,
    altered: false,
    sealed: false,
    graded: false,
    shippingAvailable: true,
    sellerComment: ' sharp edges ',
    location: 'box1·2',
    photoUrls: ['https://cdn/p1.jpg'],
    status: 'paused',
    sellerUid: 'u-1',
    sourceListingId: 'ct:44',
    source: 'cardtrader_seller_import',
  };
  assert.deepEqual(Object.keys(offerFromInventoryRow(camel)).sort(), CARRIED);
  const offer = offerFromInventoryRow(camel);
  assert.equal(offer.sellerComment, 'sharp edges', 'text is trimmed');
  assert.equal(offer.status, 'paused');

  // The stored book of the listing read keeps the server's snake_case.
  const snake = offerFromInventoryRow({
    listing_id: 'l-2',
    card_id: '222302',
    price_pkn: '1800',
    quantity_available: 1,
    condition: 'LP',
    language: 'JP',
    foil_state: 'holo',
    first_edition: true,
    grading_company: 'PSA',
    grade: '9',
    certification_id: '12345',
    shipping_available: false,
    seller_comment: 'JP first print',
    photo_urls: [],
    source_listing_id: 'cardtrader:7',
    seller_uid: 'u-2',
  });
  assert.equal(snake.id, 'l-2');
  assert.equal(snake.cardId, '222302');
  assert.equal(snake.pricePkn, 1800, 'a numeric string reads as a number');
  assert.equal(snake.quantityAvailable, 1);
  assert.equal(snake.foilState, 'holo');
  assert.equal(snake.firstEdition, true, 'snake 1st edition flag');
  assert.equal(snake.gradingCompany, 'PSA');
  assert.equal(snake.certificationId, '12345');
  assert.equal(snake.shippingAvailable, false);
  assert.equal(snake.sellerComment, 'JP first print');
  assert.equal(snake.sourceListingId, 'cardtrader:7');
  assert.equal(snake.sellerUid, 'u-2');
  assert.equal(snake.status, 'active', 'a row without a status is live');
  assert.equal(snake.signed, false, 'absent flags are false, not undefined');
  assert.deepEqual(snake.photoUrls, []);
});

test('the card and identity props come from the row alone', () => {
  const row = {
    card_id: '222410',
    card_name: 'Pikachu',
    card_image_url: 'https://cdn/pikachu.jpg',
    set_name: 'Base Set',
    collector_number: '58/102',
  };
  assert.deepEqual(cardFromInventoryRow(row), {
    id: '222410',
    name: 'Pikachu',
    imageUrl: 'https://cdn/pikachu.jpg',
    heroImageUrl: 'https://cdn/pikachu.jpg',
    set: 'Base Set',
  });
  assert.deepEqual(identityFromInventoryRow(row), { set: 'Base Set', number: '58/102' });
  // A row of only a name (an old book) still reads.
  assert.equal(cardFromInventoryRow({ name: 'Charizard' }).name, 'Charizard');
  assert.deepEqual(identityFromInventoryRow({}), { set: '', number: '' });
});

test('an edited row merges into the book; the others keep their objects', () => {
  const a = { id: 'l-1', pricePkn: 420, cardName: 'Pikachu', location: 'box1·2' };
  const b = { id: 'l-2', pricePkn: 1800 };
  const rows = [a, b];
  const next = applyEditedRow(rows, { id: 'l-1', pricePkn: 460, condition: 'NM' });
  assert.notEqual(next, rows, 'a new array, so the signal notifies');
  assert.equal(next[0].pricePkn, 460);
  assert.equal(next[0].condition, 'NM');
  assert.equal(next[0].cardName, 'Pikachu', 'fields the answer lacks stay');
  assert.equal(next[0].location, 'box1·2');
  assert.equal(next[1], b, 'an untouched row is the same object');

  // Unknown id, or an answer without one: nothing changes.
  assert.equal(applyEditedRow(rows, { id: 'l-9', pricePkn: 1 }), rows);
  assert.equal(applyEditedRow(rows, { pricePkn: 1 }), rows);
  assert.deepEqual(applyEditedRow(null, { id: 'l-1' }), [], 'no book loaded yet');
});

test('an unlist leaves the book', () => {
  const rows = [{ id: 'l-1' }, { id: 'l-2' }, { id: 'l-3' }];
  const next = removeListingRow(rows, 'l-2');
  assert.deepEqual(next.map((row) => row.id), ['l-1', 'l-3']);
  // Nothing to remove: the same array, so the board does not repaint.
  assert.equal(removeListingRow(rows, 'l-9'), rows);
  assert.equal(removeListingRow(rows, ''), rows);
});

test('a CardTrader link is the server’s product id rule', () => {
  assert.equal(cardtraderLinked({ sourceListingId: 'ct:44' }), true);
  assert.equal(cardtraderLinked({ source_listing_id: 'CARDTRADER:7' }), true);
  assert.equal(cardtraderLinked({ sourceListingId: ' ct:1234567890 ' }), true);
  assert.equal(cardtraderLinked({ sourceListingId: 'ct:' }), false, 'no digits');
  assert.equal(cardtraderLinked({ sourceListingId: 'ct:12a' }), false, 'not only digits');
  assert.equal(cardtraderLinked({ sourceListingId: 'scan:1' }), false);
  assert.equal(cardtraderLinked({ sourceListingId: 'pokoin:1' }), false);
  assert.equal(cardtraderLinked({}), false);
});

const row = { id: 'l-1', cardId: '222410', condition: 'NM', language: 'EN' };
const comp = (extra = {}) => ({
  [`${row.cardId}:NM:EN:`]: {
    ctMatchedPkn: 431,
    ctMatchedGrossPkn: 460,
    ctBasis: 'pro',
    pokoinCheapestPkn: 440,
    tcgplayer: [
      { marketPrice: 4.2, subtype: 'Standard', sourceTimestamp: '2026-11-07' },
      { marketPrice: 5.1, subtype: 'Holofoil', sourceTimestamp: '2026-11-07' },
    ],
    sources: {
      cardmarketoffers: {
        asOf: '2026-11-07',
        pro: { CLFE: { pkn: 400, offers: 3, countsComplete: true } },
        private: { CLFE: { pkn: 380, offers: 5, countsComplete: true } },
      },
    },
    ...extra,
  },
});

test('the editor presets are the four PKN markets in order, then TCGplayer', () => {
  const presets = listingPresets(comp(), row);
  assert.deepEqual(presets.map((preset) => preset.id), ['cardtrader', 'cardmarketpro', 'cardmarketprivate', 'pokoin', 'tcgplayer']);
  assert.deepEqual(presets.map((preset) => preset.label), ['CardTrader market', 'Cardmarket pro', 'Cardmarket private', 'Pokoin cheapest', 'TCGplayer']);
  assert.equal(presets[0].pkn, 431, 'CardTrader is the net');
  assert.match(presets[0].title, /Ask 460 PKN\./, 'the ask sits in the hover text');
  assert.equal(presets[1].pkn, 400);
  assert.equal(presets[2].pkn, 380);
  assert.equal(presets[3].pkn, 440);
  assert.equal(presets[3].title, 'Cheapest active Pokoin listing.');
  const tcg = presets[4];
  assert.equal(tcg.reference, true, 'TCGplayer is shown, never clicked');
  assert.equal(tcg.usdLow, 4.2);
  assert.equal(tcg.usdHigh, 5.1);
  assert.equal(tcg.pkn, undefined, 'no USD is converted to PKN');
});

test('a source without a value is no preset', () => {
  assert.deepEqual(listingPresets(comp({ pokoinCheapestPkn: null, tcgplayer: [] }), row)
    .map((preset) => preset.id), ['cardtrader', 'cardmarketpro', 'cardmarketprivate']);
  assert.deepEqual(listingPresets(comp({ ctMatchedPkn: 0, sources: {}, pokoinCheapestPkn: 0 }), row)
    .map((preset) => preset.id), ['tcgplayer'], 'only the USD reference is left, and it is not clickable');
  assert.deepEqual(listingPresets({}, row), [], 'no comp for this row');
  assert.deepEqual(listingPresets(null, row), []);
  assert.deepEqual(listingPresets(comp(), null), [], 'a row that is not there');
});

const form = {
  amount: 460,
  quantity: 2,
  condition: 'NM',
  language: 'EN',
  foil: 'reverse',
  flags: { firstEd: false, sealed: false, graded: false, shipping: true },
  comment: '  sharp edges  ',
  company: 'PSA',
  grade: '9',
  cert: '12345',
  location: 'box1·3',
  sendLocation: true,
  priceTyped: true,
  sellerUid: 'u-1',
};

test('an edit never restates the import, the catalogue or the options it does not show', () => {
  const imported = { id: 'l-1', status: 'active', pricePkn: 420, source: 'cardtrader_seller_import', sourceListingId: 'ct:44' };
  const body = editListingBody(form, imported);
  for (const forbidden of ['source', 'sourceListingId', 'cardName', 'cardImageUrl', 'setName', 'collectorNumber', 'reserveAvailable', 'nftAvailable', 'signed', 'altered']) {
    assert.equal(Object.hasOwn(body, forbidden), false, `${forbidden} is not the seller's to restate`);
  }
  assert.deepEqual(body, {
    condition: 'NM',
    language: 'EN',
    quantityAvailable: 2,
    foilState: 'reverse',
    reverse: true,
    firstEdition: false,
    sealed: false,
    graded: false,
    gradingCompany: null,
    grade: null,
    certificationId: null,
    shippingAvailable: true,
    sellerComment: 'sharp edges',
    status: 'active',
    pricePkn: 460,
    pricingGroupId: null,
    location: 'box1·3',
    sellerUid: 'u-1',
  });
});

test('the price goes only when the seller typed a new one', () => {
  const editing = { id: 'l-1', status: 'active', pricePkn: 420 };
  const fields = editListingBody({ ...form, priceTyped: false }, editing);
  assert.equal(Object.hasOwn(fields, 'pricePkn'), false);
  assert.equal(Object.hasOwn(fields, 'pricingGroupId'), false);
  // Typed the price it already has: nothing to send either.
  assert.equal(Object.hasOwn(editListingBody({ ...form, amount: 420 }, editing), 'pricePkn'), false);
  // The stored location is only resent when the server said where it is.
  assert.equal(Object.hasOwn(editListingBody({ ...form, sendLocation: false }, editing), 'location'), false);
});

test('a paused listing stays paused, a live one stays live', () => {
  assert.equal(editListingBody(form, { id: 'l-1', status: 'paused', pricePkn: 420 }).status, 'paused');
  assert.equal(editListingBody(form, { id: 'l-1', status: 'PAUSED ', pricePkn: 420 }).status, 'paused');
  assert.equal(editListingBody(form, { id: 'l-1', status: 'active', pricePkn: 420 }).status, 'active');
  assert.equal(editListingBody(form, { id: 'l-1', price_pkn: 420 }).status, 'active', 'no status read is live');
});

test('the Signed and Altered chips send their flag, nothing else does', () => {
  const editing = { id: 'l-1', status: 'active', pricePkn: 420 };
  const flags = { ...form.flags, signed: true, altered: true };
  const shown = editListingBody({ ...form, flags, showSigned: true, showAltered: true }, editing);
  assert.deepEqual({ signed: shown.signed, altered: shown.altered }, { signed: true, altered: true });
  assert.deepEqual(
    editListingBody({ ...form, flags: { ...flags, signed: false, altered: false }, showSigned: true, showAltered: true }, editing),
    { ...editListingBody(form, editing), signed: false, altered: false },
    'pressing the chip off clears the flag',
  );
  const hidden = editListingBody({ ...form, flags }, editing);
  assert.equal(Object.hasOwn(hidden, 'signed'), false, 'without the chip the stored flag survives');
  assert.equal(Object.hasOwn(hidden, 'altered'), false);
});

test('a graded edit carries company, grade and certification', () => {
  const body = editListingBody({ ...form, flags: { ...form.flags, graded: true, shipping: false } }, { id: 'l-1', pricePkn: 420 });
  assert.equal(body.graded, true);
  assert.equal(body.gradingCompany, 'PSA');
  assert.equal(body.grade, '9');
  assert.equal(body.certificationId, '12345');
  assert.equal(body.shippingAvailable, false);
  // Clearing the Graded chip blanks the slab fields, as the form always did.
  const bare = editListingBody({ ...form, flags: { ...form.flags, graded: false }, company: 'PSA', grade: '9' }, { id: 'l-1', pricePkn: 420 });
  assert.equal(bare.gradingCompany, null);
  assert.equal(bare.grade, null);
});

const STRATEGIES = [
  { id: 's1', name: 'Undercut 5%' },
  { id: 's2', name: 'Match CardTrader' },
];
const GROUPS = [
  { id: 'g1', name: 'Riftbound bulk', strategyId: 's1' },
  { id: 'g2', name: 'Bulk cheap', strategyId: 's2' },
];

test('the Pricing menu names what the listing follows now', () => {
  const inGroup = { memberships: new Map([['l-1', 'g1']]), groups: GROUPS, strategies: STRATEGIES, listingId: 'l-1' };
  assert.equal(pricingMenuLabel(inGroup), 'Group: Riftbound bulk · Undercut 5%');
  assert.equal(pricingGroupOf(inGroup.memberships, 'l-1'), 'g1');
  // Not a member of anything: the price is the seller's own.
  assert.equal(pricingMenuLabel({ ...inGroup, memberships: new Map() }), 'Custom price');
  assert.equal(pricingMenuLabel({ ...inGroup, memberships: [['l-2', 'g2']] }), 'Custom price');
  // The server's pairs and the store's Map say the same thing.
  assert.equal(pricingMenuLabel({ ...inGroup, memberships: [['l-1', 'g2']] }), 'Group: Bulk cheap · Match CardTrader');
});

test('the Pricing menu lists custom, the groups, the strategies, then new', () => {
  const kinds = pricingMenuEntries({ groups: GROUPS, strategies: STRATEGIES }).map((entry) => `${entry.kind}:${entry.id}`);
  assert.deepEqual(kinds, ['custom:', 'group:g1', 'group:g2', 'strategy:s1', 'strategy:s2', 'separator:', 'new:']);
  const entries = pricingMenuEntries({ groups: GROUPS, strategies: STRATEGIES });
  assert.equal(entries[0].label, 'Custom price');
  assert.equal(entries[1].label, 'Group Riftbound bulk · Undercut 5%');
  assert.equal(entries[4].label, 'Match CardTrader');
  assert.equal(entries[entries.length - 1].label, 'New strategy…');
  assert.deepEqual(pricingMenuEntries({}), [
    { kind: 'custom', id: '', label: 'Custom price' },
    { kind: 'separator', id: '', label: '' },
    { kind: 'new', id: '', label: 'New strategy…' },
  ]);
});

test('a picked group or strategy is dry-run for this listing alone', () => {
  assert.deepEqual(pricingDryRunBody({ kind: 'group', id: 'g1' }, GROUPS, 'l-1'), { strategyId: 's1', listingIds: ['l-1'], dryRun: true });
  assert.deepEqual(pricingDryRunBody({ kind: 'strategy', id: 's2' }, GROUPS, 'l-1'), { strategyId: 's2', listingIds: ['l-1'], dryRun: true });
  assert.equal(pricingDryRunBody({ kind: 'custom', id: '' }, GROUPS, 'l-1'), null);
  assert.equal(pricingDryRunBody({ kind: 'group', id: 'g1' }, [{ id: 'g1', name: 'No strategy' }], 'l-1'), null);
  assert.deepEqual(pricingDryRunPrice({ plan: [{ target: 610, current: 585 }] }, 585), 610);
  assert.equal(pricingDryRunPrice({ plan: [], unchanged: 1 }, 585), 585, 'already at the strategy price');
  assert.equal(pricingDryRunPrice({ plan: [], noComp: 1 }, 585), null, 'no market price for this card');
});

test('one save click patches first, then joins the group and prices', () => {
  assert.deepEqual(pricingSavePlan({ kind: 'custom', id: '' }, 'l-1'), [{ call: 'patch', priceInPatch: true }]);
  assert.deepEqual(pricingSavePlan({ kind: 'strategy', id: 's1' }, 'l-1'), [
    { call: 'patch', priceInPatch: false },
    { call: 'apply', body: { strategyId: 's1', listingIds: ['l-1'] } },
  ]);
  assert.deepEqual(pricingSavePlan({ kind: 'group', id: 'g1' }, 'l-1'), [
    { call: 'patch', priceInPatch: false },
    { call: 'saveGroup', body: { groupId: 'g1', add: ['l-1'] } },
    { call: 'apply', body: { groupId: 'g1', listingIds: ['l-1'] } },
  ]);
  // A row with no id cannot be priced: only the patch.
  assert.deepEqual(pricingSavePlan({ kind: 'group', id: 'g1' }, ''), [{ call: 'patch', priceInPatch: false }]);
});

// ── MI-R002 review: the drawer's own rules ──────────────────────────────────

const FIELDS = {
  pricePkn: 1800,
  qty: '1',
  condition: 'NM',
  language: 'EN',
  foil: 'standard',
  comment: '',
  company: 'PSA',
  grade: '',
  cert: '',
  chips: { firstEd: false, sealed: false, graded: false, shipping: true, signed: false, altered: false },
  photos: [],
  pricing: null,
};

test('the dirty check compares the price in PKN, not the string in the field', () => {
  const baseline = listingFormState(FIELDS);
  // A DKK seller: the field shows 28.58 for the same 1800 PKN, which is not an edit.
  assert.equal(listingFormEdited(baseline, { ...FIELDS, pricePkn: 1800 }), false);
  assert.equal(listingFormEdited(baseline, { ...FIELDS, pricePkn: 1799 }), true, 'another number is an edit');
  assert.equal(listingFormEdited(baseline, { ...FIELDS, qty: '2' }), true);
  assert.equal(listingFormEdited(baseline, { ...FIELDS, comment: 'sharp edges' }), true);
  assert.equal(listingFormEdited(baseline, { ...FIELDS, chips: { ...FIELDS.chips, graded: true } }), true);
  assert.equal(listingFormEdited(baseline, { ...FIELDS, photos: ['https://cdn/a.jpg'] }), true);
  assert.equal(listingFormEdited(baseline, { ...FIELDS, pricing: { kind: 'strategy', id: 's1' } }), true, 'a pricing pick is an edit');
  assert.equal(listingFormEdited(null, FIELDS), false, 'nothing to compare against is not dirty');
});

test('switching rows carries nothing of the row left behind', () => {
  const rowA = offerFromInventoryRow({ id: 'l-1', photoUrls: ['https://cdn/a.jpg', 'https://cdn/b.jpg', 'https://cdn/c.jpg'] });
  const rowB = offerFromInventoryRow({ id: 'l-2' });
  assert.deepEqual(rowEditorReset(rowA).photos, ['https://cdn/a.jpg', 'https://cdn/b.jpg'], 'at most what the form shows');
  const reset = rowEditorReset(rowB);
  assert.deepEqual(reset.photos, [], 'row A has two photos; they must not be saved onto row B');
  assert.equal(reset.ownLocation, null, 'the server has not said where this row is kept yet');
  assert.equal(reset.stockReady, false, 'so a save cannot reuse the other row\'s answer');
  assert.deepEqual(reset.stockBoxes, []);
  assert.equal(reset.boxTouched, false);
  assert.equal(reset.priceTyped, false);
  assert.deepEqual(rowEditorReset(null).photos, []);
});

test('a group or strategy pick takes the typed price out of the PATCH', () => {
  assert.equal(patchCarriesPrice(null, true), true, 'a typed price with no pick is the seller\'s');
  assert.equal(patchCarriesPrice(CUSTOM_PRICING, true), true);
  assert.equal(patchCarriesPrice({ kind: 'strategy', id: 's1' }, true), false, 'typing 500 then picking Undercut sends no price');
  assert.equal(patchCarriesPrice({ kind: 'group', id: 'g1' }, true), false);
  assert.equal(patchCarriesPrice(CUSTOM_PRICING, false), false);
  const typed = { ...form, priceTyped: patchCarriesPrice({ kind: 'strategy', id: 's1' }, form.priceTyped) };
  const body = editListingBody(typed, { id: 'l-1', status: 'active', pricePkn: 420 });
  assert.equal(Object.hasOwn(body, 'pricePkn'), false, 'the rule sets the price after the PATCH');
  assert.equal(Object.hasOwn(body, 'pricingGroupId'), false, 'and the listing is not pushed out of its group');
});

test('only the newest dry run answers for the row it was asked on', () => {
  assert.equal(pricingAnswerCounts({ token: 3, latest: 3, listingId: 'l-1', currentId: 'l-1' }), true);
  assert.equal(pricingAnswerCounts({ token: 2, latest: 3, listingId: 'l-1', currentId: 'l-1' }), false, 'a later pick or a typed price wins');
  assert.equal(pricingAnswerCounts({ token: 3, latest: 3, listingId: 'l-1', currentId: 'l-2' }), false, 'the drawer moved to another row');
  assert.equal(pricingAnswerCounts({ token: 0, latest: 0, listingId: 'l-1', currentId: 'l-1' }), true);
  assert.equal(pricingAnswerCounts({ latest: 1, listingId: 'l-1', currentId: 'l-1' }), false, 'no request, no answer');
});

test('a typed price takes the listing out of the group it is already in', () => {
  // Nothing had been picked in this edit: the menu still read the membership,
  // so 40 typed into the price field left it saying "Group: Base Set holos".
  assert.equal(ownPriceChoice({ picked: null, inGroup: true }).label, 'Custom price');
  assert.equal(ownPriceChoice({ picked: { kind: 'strategy', id: 's-1' }, inGroup: false }).label, 'Custom price');
  assert.equal(ownPriceChoice({ picked: { kind: 'group', id: 'g-1' }, inGroup: true }).label, 'Custom price');
  assert.equal(ownPriceChoice({ picked: CUSTOM_PRICING, inGroup: true }), CUSTOM_PRICING, 'a second keystroke changes nothing');
  // A listing that follows no rule at all already reads "Custom price", so the
  // field keeps its own value rather than a pick that says the same thing.
  assert.equal(ownPriceChoice({ picked: null, inGroup: false }), null, 'there was nothing to leave');
  assert.equal(pricingMenuLabel({ memberships: [], groups: [], strategies: [], listingId: 'l-1', ctx: null }), 'Custom price');
  // The menu marks which row is in force, and only rows that can be in force.
  const custom = { kind: 'custom', id: '' };
  assert.equal(pricingEntryChosen({ entry: custom, picked: null, inGroup: false }), true, 'a price with no rule behind it already reads custom');
  assert.equal(pricingEntryChosen({ entry: custom, picked: null, inGroup: true }), false, 'the group still prices it');
  assert.equal(pricingEntryChosen({ entry: custom, picked: CUSTOM_PRICING, inGroup: true }), true, 'typing made it the seller\'s');
  assert.equal(pricingEntryChosen({ entry: custom, picked: { kind: 'group', id: 'g-1' } }), false);
  assert.equal(pricingEntryChosen({ entry: { kind: 'group', id: 'g-1' }, picked: { kind: 'group', id: 'g-1' } }), true);
  assert.equal(pricingEntryChosen({ entry: { kind: 'group', id: 'g-2' }, picked: CUSTOM_PRICING, inGroup: true }), false);
  assert.equal(pricingEntryChosen({ entry: { kind: 'new', id: '' }, picked: CUSTOM_PRICING, inGroup: true }), false, '"New strategy…" is an action, never the choice');
});

test('Custom price goes back to the listing\'s own number, not the rule\'s preview', () => {
  assert.equal(pricingFieldPkn(CUSTOM_PRICING, 1800), 1800);
  assert.equal(pricingFieldPkn({ kind: 'strategy', id: 's1' }, 1800), null, 'a rule has no number until its dry run');
  assert.equal(pricingFieldPkn(CUSTOM_PRICING, null), null);
});

test('a 200 answer that failed the CardTrader side leaves a note for the board', () => {
  assert.equal(cardtraderWarning({ cardtrader: { ok: false, error: 'CardTrader refused that change.' } }), 'CardTrader refused that change.');
  assert.equal(cardtraderWarning({ cardtrader: { ok: false } }), 'CardTrader push failed.', 'an error without a message still says something');
  assert.equal(cardtraderWarning({ cardtrader: { ok: true } }), '', 'a good push says nothing extra');
  assert.equal(cardtraderWarning({ listing: { id: 'l-1' } }), '', 'an unlinked listing has no CardTrader side');

  const saved = { id: 'l-1', pricePkn: 1800, condition: 'LP' };
  const priced = listingSaveOutcome({ saved, pricedPkn: 1650 });
  assert.deepEqual(priced.row, { id: 'l-1', pricePkn: 1650, condition: 'LP' }, 'the row shows the price the rule set');
  assert.equal(saved.pricePkn, 1800, 'the answer itself is never rewritten');
  assert.equal(priced.keepOpen, false);
  assert.equal(priced.note, '');

  // The PATCH worked and the pricing step after it did not: the board row still
  // takes the saved fields, and the seller stays in the drawer.
  const failed = listingSaveOutcome({ saved, pricingFailed: 'the market was unreachable' });
  assert.equal(failed.keepOpen, true);
  assert.equal(failed.pricingFailed, 'the market was unreachable');
  assert.deepEqual(failed.row, { id: 'l-1', pricePkn: 1800, condition: 'LP' });

  assert.deepEqual(listingSaveOutcome({ saved: { listing: { id: 'l-2' } } }).row, { id: 'l-2' });
  assert.equal(listingSaveOutcome({}).row, null, 'nothing to write back');
});

test('focus goes back to the row the drawer last showed', () => {
  const nodes = [
    { dataset: { listingId: 'l-1' } },
    { dataset: { listingId: 'l-2' } },
  ];
  assert.equal(listingRowNode(nodes, 'l-2'), nodes[1], 'looked up by row id when it is needed');
  assert.equal(listingRowNode(nodes, 'l-gone'), null, 'a row that left the book has no node');
  assert.equal(listingRowNode([{ dataset: {} }, nodes[0]], 'l-1'), nodes[0], 'rows without an id are passed over');
  assert.equal(listingRowNode(nodes, ''), null);
  assert.equal(listingRowNode(null, 'l-1'), null);
});

test('a close over unsaved edits is a discard exactly when a switch is', () => {
  // Item 9: Escape and X asked nothing while a row switch asked, so the same
  // edits were discarded silently one way and refused the other.
  assert.equal(dropsUnsavedEdits({ dirty: true, openId: 'l-1', nextId: 'l-2' }), true, 'another row');
  assert.equal(dropsUnsavedEdits({ dirty: true, openId: 'l-1' }), true, 'closing the panel drops them too');
  assert.equal(dropsUnsavedEdits({ dirty: true, openId: 'l-1', nextId: 'l-1' }), false, 'the same row again keeps them');
  assert.equal(dropsUnsavedEdits({ dirty: false, openId: 'l-1' }), false, 'nothing to discard, nothing to ask');
  assert.equal(dropsUnsavedEdits({ dirty: true, openId: '' }), false, 'no row open');
});

test('the drawer keeps Vault and Shipping out of the card\'s properties', () => {
  const chips = [
    { key: 'firstEd', label: '1st Ed.' },
    { key: 'sealed', label: 'Vault' },
    { key: 'graded', label: 'Graded' },
    { key: 'shipping', label: 'Shipping' },
  ];
  const split = drawerChipSplit(chips);
  assert.deepEqual(split.property.map((chip) => chip.key), ['firstEd', 'graded']);
  assert.deepEqual(split.listing.map((chip) => chip.key), ['sealed', 'shipping']);
  assert.deepEqual(drawerChipSplit([]), { property: [], listing: [] });
  assert.deepEqual(drawerChipSplit(null), { property: [], listing: [] });
});

test('a new listing has one body, whichever sell form writes it', () => {
  assert.deepEqual(listingCreateBody({
    cardId: '222410',
    sellerName: 'nez',
    sellerCountry: 'DK',
    amount: 2642,
    quantity: '3',
    condition: 'NM',
    language: 'EN',
    foil: 'reverse',
    flags: { firstEd: true, sealed: false, graded: false, shipping: true },
    comment: ' sharp edges ',
    location: 'box1·2',
    cardName: 'Charizard',
    cardImageUrl: 'https://cdn/c.jpg',
    setName: 'Base Set',
    collectorNumber: '4/102',
  }), {
    cardId: '222410',
    sellerName: 'nez',
    sellerCountry: 'DK',
    shipFromCountry: 'DK',
    sellerReputationLabel: 'New',
    targets: { pokoin: true, cardtrader: false },
    condition: 'NM',
    language: 'EN',
    pricePkn: 2642,
    quantityAvailable: 3,
    signed: false,
    reverse: true,
    firstEdition: true,
    foilState: 'reverse',
    sealed: false,
    graded: false,
    gradingCompany: null,
    grade: null,
    certificationId: null,
    shippingAvailable: true,
    reserveAvailable: false,
    nftAvailable: false,
    sellerComment: 'sharp edges',
    location: 'box1·2',
    source: 'pokoin_user_listing',
    cardName: 'Charizard',
    cardImageUrl: 'https://cdn/c.jpg',
    setName: 'Base Set',
    collectorNumber: '4/102',
  });
});

test('a listing create body carries the card game for CardTrader', () => {
  const body = listingCreateBody({
    cardId: '801678',
    amount: 8176,
    quantity: 1,
    condition: 'NM',
    language: 'EN',
    foil: 'standard',
    marketplaceGame: 'magic',
    targets: { pokoin: true, cardtrader: true },
  });
  assert.equal(body.marketplaceGame, 'magic');
  assert.deepEqual(body.targets, { pokoin: true, cardtrader: true });
});

test('what a surface does not show takes the desk form\'s default, never a guess', () => {
  // Quick Sell has the facets and the copies only: no pricing targets to pick,
  // no grading fields, no comment, and the listing goes to Pokoin.
  const body = listingCreateBody({
    cardId: '991',
    amount: 40,
    quantity: 2,
    condition: 'EX',
    language: 'JP',
    foil: 'standard',
    flags: { firstEd: false, shipping: true },
  });
  assert.deepEqual(body.targets, { pokoin: true, cardtrader: false });
  assert.equal(body.reverse, false);
  assert.equal(body.foilState, 'standard');
  assert.equal(body.graded, false);
  assert.equal(body.gradingCompany, null);
  assert.equal(body.location, '');
  // A private note to a buyer has no place here: the public comment stays empty.
  assert.equal(body.sellerComment, '');
  const withNote = listingCreateBody({ cardId: '991', amount: 40, quantity: 2, buyerMessage: 'sleeved since opening' });
  assert.equal(JSON.stringify(withNote).includes('sleeved'), false, 'the body has no path for a note');
});

test('the graded line is filled only by a graded listing, and CardTrader only by a choice', () => {
  const graded = listingCreateBody({
    flags: { graded: true },
    company: ' PSA ',
    grade: ' 10 ',
    cert: ' 1234 ',
    targets: { cardtrader: true },
  });
  assert.equal(graded.graded, true);
  assert.deepEqual([graded.gradingCompany, graded.grade, graded.certificationId], ['PSA', '10', '1234']);
  assert.deepEqual(graded.targets, { pokoin: true, cardtrader: true }, 'an explicit pokoin:false still lists on Pokoin');
  assert.deepEqual(listingCreateBody({ flags: { graded: false }, company: 'PSA' }).gradingCompany, null);
});

test('the ask check is the sentence both sell forms show', () => {
  assert.equal(listingAskProblem(2642, 1), '');
  assert.equal(listingAskProblem(0.5, '3'), '', 'a sub-PKN ask is still a price, and a string qty is a count');
  assert.equal(listingAskProblem(LISTING_MAX_COPIES, String(LISTING_MAX_COPIES)), '');
  assert.equal(listingAskProblem(0, 1), 'Enter a valid price and quantity.');
  assert.equal(listingAskProblem(null, 1), 'Enter a valid price and quantity.', 'an empty price field');
  assert.equal(listingAskProblem(Number.NaN, 1), 'Enter a valid price and quantity.');
  assert.equal(listingAskProblem(10, 0), 'Enter a valid price and quantity.');
  assert.equal(listingAskProblem(10, LISTING_MAX_COPIES + 1), 'Enter a valid price and quantity.');
  assert.equal(listingAskProblem(10, ''), 'Enter a valid price and quantity.');
  assert.equal(listingAskProblem(0, 1, { collectionOnly: true }), '', 'collection-only items allow price 0');
});

test('collection-only and backdated acquiredAt flow cleanly through create and edit bodies', () => {
  const created = listingCreateBody({
    cardId: '211072',
    sellerCountry: 'DK',
    condition: 'NM',
    language: 'EN',
    amount: 0,
    quantity: '1',
    flags: { sealed: true, shipping: true },
    targets: { pokoin: true, cardtrader: true },
    collectionOnly: true,
    acquiredAt: '2013-02-06',
  });
  assert.equal(created.status, 'paused');
  assert.equal(created.pricePkn, 0);
  assert.equal(created.shippingAvailable, false);
  assert.equal(created.targets.cardtrader, false);
  assert.equal(created.acquiredAt, '2013-02-06');

  const edited = editListingBody({
    condition: 'NM',
    language: 'EN',
    quantity: 1,
    foil: 'standard',
    flags: { sealed: true, shipping: true },
    amount: 0,
    collectionOnly: true,
    acquiredAt: '2018-05-04',
  }, { status: 'active', pricePkn: 500 });
  assert.equal(edited.status, 'paused');
  assert.equal(edited.pricePkn, 0);
  assert.equal(edited.shippingAvailable, false);
  assert.equal(edited.acquiredAt, '2018-05-04');
});

test('offerFromInventoryRow preserves createdAt and dirty tracking detects acquiredAt / collectionOnly edits', () => {
  const fromSnake = offerFromInventoryRow({ id: 'l1', card_id: '211072', created_at: '2016-07-06T00:00:00Z' });
  assert.equal(fromSnake.createdAt, '2016-07-06T00:00:00Z');
  const fromCamel = offerFromInventoryRow({ id: 'l2', cardId: '211072', createdAt: '2020-01-15T12:00:00Z' });
  assert.equal(fromCamel.createdAt, '2020-01-15T12:00:00Z');

  const base = listingFormState({ pricePkn: 100, qty: '1', acquiredAt: '2020-01-15', collectionOnly: false });
  assert.equal(listingFormEdited(base, { pricePkn: 100, qty: '1', acquiredAt: '2020-01-15', collectionOnly: false }), false);
  assert.equal(listingFormEdited(base, { pricePkn: 100, qty: '1', acquiredAt: '2019-06-01', collectionOnly: false }), true);
  assert.equal(listingFormEdited(base, { pricePkn: 100, qty: '1', acquiredAt: '2020-01-15', collectionOnly: true }), true);
});

test('desk sell-form gives location/comment/acquiredAt/collectionOnly a full wrapping row above targets', () => {
  const css = readFileSync(new URL('./styles.css', import.meta.url), 'utf8');
  assert.match(css, /"price options"\s+"place place"\s+"targets targets"/);
  assert.match(css, /\.sell-field\.collection-only-toggle\s*\{[^}]*display:\s*inline-flex/);
  assert.match(css, /\.sell-field\.collection-only-toggle input\[type='checkbox'\]\s*\{[^}]*width:\s*1rem/);
});

test('buildBulkEditPatch only includes explicitly changed fields and clears location/comment when requested', () => {
  assert.deepEqual(buildBulkEditPatch({
    status: 'keep',
    condition: 'keep',
    language: 'keep',
    foilState: 'keep',
    locationMode: 'keep',
    quantity: '',
    firstEdition: 'keep',
    signed: 'keep',
    altered: 'keep',
    sealed: 'keep',
    commentMode: 'keep',
  }), {});

  assert.deepEqual(buildBulkEditPatch({
    status: 'paused',
    condition: 'SP',
    language: 'IT',
    foilState: 'reverse',
    locationMode: 'set',
    location: 'BOX-1',
    quantity: '4',
    firstEdition: 'on',
    signed: 'off',
    altered: 'keep',
    sealed: 'keep',
    commentMode: 'clear',
  }), {
    status: 'paused',
    condition: 'SP',
    language: 'IT',
    foilState: 'reverse',
    reverse: true,
    location: 'BOX-1',
    quantityAvailable: 4,
    firstEdition: true,
    signed: false,
    sellerComment: '',
  });
});

test('applyBulkEditedRows updates patched listings, drops removed ids, and preserves untouched row identity', () => {
  const r1 = { id: 'a', condition: 'NM', status: 'active' };
  const r2 = { id: 'b', condition: 'NM', status: 'active' };
  const r3 = { id: 'c', condition: 'PL', status: 'active' };
  const next = applyBulkEditedRows([r1, r2, r3], [{ id: 'a', condition: 'SP' }], ['b']);
  assert.equal(next.length, 2);
  assert.equal(next[0].condition, 'SP');
  assert.equal(next[1], r3);
  assert.equal(bulkEditSummaryLine({ updated: 3, failed: 1 }), '3 listings updated. 1 could not be changed.');
  assert.equal(bulkEditSummaryLine({ removed: 78 }), '78 listings removed.');
  assert.equal(bulkPatchChunkSize({ status: 'inactive' }), 200);
  assert.equal(bulkPatchChunkSize({ location: 'BOX-1', quantityAvailable: 2 }), 200);
  assert.equal(bulkPatchChunkSize({ condition: 'SP' }), 20);
  assert.equal(bulkPatchChunkSize({ foilState: 'reverse', reverse: true }), 20);
  assert.equal(bulkFailureLine([]), '');
  assert.equal(
    bulkFailureLine([
      { id: 'x', error: 'CardTrader does not support this facet.' },
      { id: 'y', error: 'CardTrader does not support this facet.' },
    ]),
    '2 listings failed (kept selected). CardTrader does not support this facet.',
  );
});

test('bulkEditTargets keeps only the rows the write would really change', () => {
  const rows = [
    { id: 'near-mint', condition: 'Near Mint' },
    { id: 'nm', condition: 'NM' },
    { id: 'mint', condition: 'M' },
    { id: 'sp', condition: 'SP' },
    { id: 'ex', condition: 'Excellent' },
    { id: 'lp', condition: 'LP' },
    { id: 'mp', condition: 'MP' },
    { id: 'blank' },
  ];
  // Narrowed to NM: SP/EX/LP are one grade, MP is worse, and both are out.
  assert.deepEqual(bulkEditTargets(rows, { condition: 'SP' }, 'NM'), ['near-mint', 'nm', 'mint', 'blank']);
  // Any condition: every row that is not already SP, and nothing that is.
  assert.deepEqual(
    bulkEditTargets(rows, { condition: 'SP' }, ''),
    ['near-mint', 'nm', 'mint', 'mp', 'blank'],
  );
  assert.deepEqual(bulkEditTargets(rows, { condition: 'SP' }, 'Any'), ['near-mint', 'nm', 'mint', 'mp', 'blank']);
  // A location-only patch compares the location, not the condition; clearing
  // the box skips the listings that hold no box already.
  const locRows = [
    { id: 'a', location: 'BOX-1', condition: 'NM' },
    { id: 'b', location: 'BOX-2', condition: 'NM' },
    { id: 'c', condition: 'NM' },
  ];
  assert.deepEqual(bulkEditTargets(locRows, { location: 'BOX-1' }), ['b', 'c']);
  assert.deepEqual(bulkEditTargets(locRows, { location: '' }, 'NM'), ['a', 'b']);
  // Status, language, quantity and flags each hold the row that already matches.
  const more = [
    { id: 'live', status: 'active', language: 'EN', quantityAvailable: 3, signed: false, sellerComment: 'hi' },
    { id: 'paused', status: 'PAUSED', language: 'en', quantity_available: '3', signed: true, seller_comment: 'hi' },
  ];
  assert.deepEqual(bulkEditTargets(more, { status: 'paused' }), ['live']);
  assert.deepEqual(bulkEditTargets(more, { language: 'en' }), []);
  assert.deepEqual(bulkEditTargets(more, { quantityAvailable: '3' }), []);
  assert.deepEqual(bulkEditTargets(more, { signed: true }), ['live']);
  assert.deepEqual(bulkEditTargets(more, { sellerComment: 'hi' }), []);
  assert.deepEqual(bulkEditTargets(more, { status: 'paused', signed: true }), ['live']);
  // Nothing staged sends nothing, even with a narrowing picked.
  assert.deepEqual(bulkEditTargets(rows, {}), []);
  assert.deepEqual(bulkEditTargets(rows, {}, 'NM'), []);
  // A row with no listing id cannot be patched.
  assert.deepEqual(bulkEditTargets([{ condition: 'NM' }, { listing_id: 'x', condition: 'NM' }], { condition: 'SP' }), ['x']);
});

test('selectionFieldSummary prints the one value the selection holds, or Mixed', () => {
  assert.deepEqual(selectionFieldSummary([], 'condition'), { count: 0, mixed: false, value: '' });
  assert.deepEqual(selectionFieldSummary(null, 'condition'), { count: 0, mixed: false, value: '' });
  assert.deepEqual(
    selectionFieldSummary([{ condition: 'SP' }, { condition: 'Slightly Played' }], 'condition'),
    { count: 2, mixed: false, value: 'SP' },
  );
  assert.equal(selectionFieldSummary([{ condition: 'NM' }, { condition: 'Poor' }], 'condition').mixed, true);
  assert.equal(selectionFieldSummary([{ language: 'it' }, { language: 'IT' }], 'language').value, 'IT');
  assert.equal(selectionFieldSummary([{ language: 'IT' }, { language: 'EN' }], 'language').mixed, true);
  assert.equal(selectionFieldSummary([{ foilState: 'foil' }, { reverse: true }], 'foilState').mixed, true);
  assert.equal(selectionFieldSummary([{ quantityAvailable: 4 }, { quantity_available: '4' }], 'quantityAvailable').value, '4');
  assert.equal(selectionFieldSummary([{ location: 'Box 4 - 12' }, {}], 'location').mixed, true);
  assert.equal(selectionFieldSummary([{ location: 'Box 4 - 12' }], 'location').value, 'Box 4 - 12');
  // A row missing the field reads as its default, so a gap is never one value.
  assert.equal(selectionFieldSummary([{ status: 'paused' }, {}], 'status').mixed, true);
  assert.equal(selectionFieldSummary([{ status: 'active' }, {}], 'status').value, 'Live');
  // Only a live row is called Live: the hint says what the listing holds today.
  assert.equal(selectionFieldSummary([{ status: 'inactive' }], 'status').value, 'Cancelled');
  assert.equal(selectionFieldSummary([{ status: 'sold_out' }], 'status').value, 'Sold out');
  assert.equal(selectionFieldSummary([{ condition: 'NM' }], 'nonsense').mixed, false);
});

test('cardtraderBulkLine follows the staged fields, the rows and the direction', () => {
  /** A linked row of the owner's book read, on sale and stocked on CardTrader. */
  const linked = (extra = {}) => ({
    id: 'l1',
    cardId: 'base1-4',
    condition: 'NM',
    language: 'EN',
    foilState: 'standard',
    firstEdition: false,
    signed: false,
    altered: false,
    status: 'active',
    quantityAvailable: 1,
    sourceListingId: 'ct:904421',
    ...extra,
  });
  const loose = { id: 'p1', cardId: 'base1-4', condition: 'NM', status: 'active', quantityAvailable: 1 };

  // A sending link is told about a staged facet, and about a quantity.
  assert.deepEqual(
    cardtraderBulkLine({ direction: 'both', rows: [linked(), linked({ id: 'l2' })], patch: { condition: 'SP' } }),
    { kind: 'push', text: 'Changes to 2 CardTrader-linked listings are sent to CardTrader too.' },
  );
  assert.equal(
    cardtraderBulkLine({ direction: 'pokoin_to_ct', rows: [linked()], patch: { quantityAvailable: 3 } }).text,
    'Changes to 1 CardTrader-linked listing is sent to CardTrader too.',
  );
  // One-way import: the change stays on Pokoin, and the bar says that instead.
  assert.deepEqual(
    cardtraderBulkLine({ direction: 'ct_to_pokoin', rows: [linked()], patch: { language: 'JP' } }),
    { kind: 'import', text: 'CardTrader link is one-way: these changes stay on Pokoin.' },
  );
  // Fields the server never copies to CardTrader say nothing about it, either way.
  for (const patch of [{ location: 'BOX-2' }, { location: '' }, { sellerComment: 'hi' }, { sealed: true }, { status: 'active' }]) {
    for (const direction of ['both', 'pokoin_to_ct', 'ct_to_pokoin', '']) {
      assert.deepEqual(cardtraderBulkLine({ direction, rows: [linked()], patch }), { kind: 'none', text: '' });
    }
  }
  // Only a row CardTrader still stocks can be sent: sold_out keeps its ct source.
  assert.deepEqual(
    cardtraderBulkLine({ direction: 'both', rows: [linked({ status: 'sold_out' })], patch: { condition: 'SP' } }),
    { kind: 'unknown', text: '1 of these is linked to CardTrader.' },
  );
  // The row as the write leaves it is what counts: staged Live puts it back on sale.
  assert.equal(
    cardtraderBulkLine({
      direction: 'both',
      rows: [linked({ status: 'sold_out' }), linked({ id: 'l2', status: 'sold_out' })],
      patch: { status: 'active', condition: 'SP' },
    }).text,
    'Changes to 2 CardTrader-linked listings are sent to CardTrader too.',
  );
  assert.equal(
    cardtraderBulkLine({
      direction: 'both',
      rows: [linked(), linked({ id: 'l2', quantityAvailable: 0 })],
      patch: { condition: 'SP' },
    }).text,
    'Changes to 1 CardTrader-linked listing is sent to CardTrader too.',
  );
  // Direction not read (or a 1-Day Ready account): the count, never a claim.
  assert.deepEqual(
    cardtraderBulkLine({ direction: '', rows: [linked(), loose], patch: { condition: 'SP' } }),
    { kind: 'unknown', text: '1 of these is linked to CardTrader.' },
  );
  assert.equal(cardtraderBulkLine({ direction: 'sideways', rows: [linked()], patch: { condition: 'SP' } }).kind, 'unknown');
  // Nothing linked says nothing; nothing staged says nothing.
  assert.deepEqual(cardtraderBulkLine({ direction: 'both', rows: [loose], patch: { condition: 'SP' } }), { kind: 'none', text: '' });
  assert.deepEqual(cardtraderBulkLine({ direction: 'both', rows: [linked()], patch: {} }), { kind: 'none', text: '' });
  // Taking a product off CardTrader is warned in every direction and in none:
  // the destroy step reads the row's link, never the direction (listing_sync.rs).
  assert.deepEqual(
    cardtraderBulkLine({ direction: 'ct_to_pokoin', rows: [linked(), linked({ id: 'l2' })], action: 'delete' }),
    { kind: 'remove', text: 'They will also be taken off CardTrader.' },
  );
  assert.deepEqual(
    cardtraderBulkLine({ direction: '', rows: [linked(), loose], action: 'delete' }),
    { kind: 'remove', text: '1 of them will also be taken off CardTrader.' },
  );
  assert.equal(
    cardtraderBulkLine({ direction: 'both', rows: [linked()], patch: { status: 'paused' } }).text,
    'They will also be taken off CardTrader.',
  );
  assert.equal(
    cardtraderBulkLine({
      direction: 'ct_to_pokoin',
      rows: [linked(), linked({ id: 'l2', quantityAvailable: 0 }), loose],
      patch: { status: 'paused' },
    }).text,
    '2 of them will also be taken off CardTrader.',
  );
});
