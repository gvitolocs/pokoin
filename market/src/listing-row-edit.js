/**
 * MyPokoin inventory row actions: a board row in the shape the desk listing
 * form reads, what an edit or an unlist does to the seller's book, the market
 * presets the editor offers, and the PATCH body of an edit.
 * Pure — no framework, no network — so the rules are testable on their own.
 */

import { inventoryMarketValue, marketAmountLabel } from './inventory-price.js';
import { rowLocationText } from './inventory-listings.js';
import { normalizeConditionGrade } from './condition-filter.js';
import { editPriceFields } from './pricing-group-note.js';
import { localizeStrategyName } from './pricer.js';
import { MAX_LISTING_PHOTOS } from './user-photos.js';

/**
 * Board rows come from two places: an API answer (camelCase) or the stored
 * book of the listing read, which keeps whatever the server sent
 * (`price_pkn`, `set_name`, …). Read one field through both spellings.
 */
function field(row, camel, snake = camel.replace(/[A-Z]/g, (ch) => `_${ch.toLowerCase()}`)) {
  const value = row?.[camel];
  return value === undefined || value === null ? row?.[snake] : value;
}

const text = (value) => String(value ?? '').trim();

function number(value) {
  if (value === undefined || value === null || value === '') return null;
  const parsed = Number(value);
  return Number.isFinite(parsed) ? parsed : null;
}

/**
 * One camelCase offer, as the listing form reads it (`listingFormFromOffer`).
 * `shippingAvailable` stays true unless the row says otherwise, like an offer.
 */
export function offerFromInventoryRow(row) {
  const photos = field(row, 'photoUrls', 'photo_urls');
  return {
    id: text(field(row, 'id') ?? field(row, 'listingId', 'listing_id')),
    cardId: text(field(row, 'cardId', 'card_id')),
    pricePkn: number(field(row, 'pricePkn', 'price_pkn')),
    quantityAvailable: number(field(row, 'quantityAvailable', 'quantity_available')),
    condition: text(field(row, 'condition')),
    language: text(field(row, 'language')),
    foilState: text(field(row, 'foilState', 'foil_state')),
    reverse: field(row, 'reverse') === true,
    firstEdition: field(row, 'firstEdition', 'first_edition') === true,
    signed: field(row, 'signed') === true,
    altered: field(row, 'altered') === true,
    sealed: field(row, 'sealed') === true,
    graded: field(row, 'graded') === true,
    gradingCompany: text(field(row, 'gradingCompany', 'grading_company')),
    grade: text(field(row, 'grade')),
    certificationId: text(field(row, 'certificationId', 'certification_id')),
    shippingAvailable: field(row, 'shippingAvailable', 'shipping_available') !== false,
    sellerComment: text(field(row, 'sellerComment', 'seller_comment')),
    location: text(field(row, 'location')),
    createdAt: text(field(row, 'createdAt', 'created_at')),
    photoUrls: Array.isArray(photos) ? photos : [],
    status: text(field(row, 'status')) || 'active',
    sellerUid: text(field(row, 'sellerUid', 'seller_uid')),
    sourceListingId: text(field(row, 'sourceListingId', 'source_listing_id')),
    source: text(field(row, 'source')),
  };
}

/** The `card` prop the listing form needs: the row is all the desk has. */
export function cardFromInventoryRow(row) {
  const image = text(field(row, 'cardImageUrl', 'card_image_url'));
  return {
    id: text(field(row, 'cardId', 'card_id')),
    name: text(field(row, 'cardName', 'card_name')) || text(field(row, 'name')),
    imageUrl: image,
    heroImageUrl: image,
    set: text(field(row, 'setName', 'set_name')),
  };
}

/** The `identity` prop (set title + collector number) from the row. */
export function identityFromInventoryRow(row) {
  return {
    set: text(field(row, 'setName', 'set_name')),
    number: text(field(row, 'collectorNumber', 'collector_number')),
  };
}

/**
 * The answer of a listing edit merged into its row: the PATCH answers the
 * fields it touched, so the rest of the row (thumbnail, location, group)
 * stays. Untouched rows keep their objects, so the board keeps their nodes.
 */
export function applyEditedRow(rows, saved) {
  const list = Array.isArray(rows) ? rows : [];
  const id = text(saved?.id);
  if (!id) return list;
  let hit = false;
  const next = list.map((row) => {
    if (text(row?.id) !== id) return row;
    hit = true;
    return { ...row, ...saved };
  });
  return hit ? next : list;
}

/**
 * The row an unlist leaves behind: none. The book is built by
 * `loadOwnerBook` → `inventoryBooks.load`, whose page walk keeps only
 * `liveInventoryListings` rows (`isLiveInventoryListing`: status active or
 * paused with copies left). `cancelListing` sets status `inactive`, so the
 * server would drop the row on the next read and the book must not keep it
 * either; leaving it would show a listing that is no longer for sale.
 */
export function removeListingRow(rows, id) {
  const list = Array.isArray(rows) ? rows : [];
  const want = text(id);
  if (!want) return list;
  const next = list.filter((row) => text(row?.id) !== want);
  return next.length === list.length ? list : next;
}

/**
 * The listing is bound to a CardTrader product, by the server's own rule
 * (`sync_core::parse_ct_product_id`): the source listing id is `ct:<digits>`
 * or `cardtrader:<digits>`. A Card Rails key alone is not a product id.
 */
export function cardtraderLinked(row) {
  const raw = text(field(row, 'sourceListingId', 'source_listing_id')).toLowerCase();
  return /^(?:ct|cardtrader):\d+$/.test(raw);
}

/** The clickable presets, in the order the editor lists them. */
const PRESET_SOURCES = [
  ['cardtrader', 'CardTrader market'],
  ['cardmarketpro', 'Cardmarket pro'],
  ['cardmarketprivate', 'Cardmarket private'],
  ['pokoin', 'Pokoin cheapest'],
];

/** The ask beside the CardTrader net belongs in the hover text. */
function presetTitle(value) {
  const title = String(value.title || '');
  const ask = marketAmountLabel(value.askPkn);
  if (!ask || /\bask\b/i.test(title)) return title;
  return `${title} Ask ${ask}.`.trim();
}

/**
 * Market prices the editor offers for one row, from a price-check `prices`
 * map (the per-game answer, keyed as `priceCheckKey`). Sources without a
 * value are left out; TCGplayer stays a reference, never a preset, because
 * its quotes are USD and nothing here converts USD to PKN.
 */
export function listingPresets(prices, row) {
  const map = prices && typeof prices === 'object' ? prices : {};
  const presets = [];
  for (const [id, label] of PRESET_SOURCES) {
    const value = inventoryMarketValue(map, row, id);
    if (!value) continue;
    presets.push({ id, label, pkn: value.value, title: presetTitle(value) });
  }
  const tcg = inventoryMarketValue(map, row, 'tcgplayer');
  if (tcg) {
    presets.push({
      id: 'tcgplayer',
      label: 'TCGplayer',
      usdLow: tcg.low,
      usdHigh: tcg.high,
      title: tcg.title,
      reference: true,
    });
  }
  return presets;
}

/**
 * The PATCH body of a listing edit, as `updateListing` wants it.
 *
 * An edit sends only what the form actually shows, and never the fields that
 * are not the seller's to restate: not `source` (a CardTrader import would
 * lose its origin), not `sourceListingId` (the product binding), not the
 * catalogue copy (`cardName`, `cardImageUrl`, `setName`, `collectorNumber`),
 * not `reserveAvailable` / `nftAvailable` (options this form has). `signed`
 * and `altered` go only when their chip is on screen, else an edit would
 * clear a flag the seller set elsewhere. The price follows `editPriceFields`
 * (only a typed price, which also takes the listing out of its group), and a
 * paused listing stays paused: un-pausing is the seller's press, not a
 * side effect of saving a comment.
 */
export function editListingBody(form = {}, editing = null) {
  const flags = form.flags || {};
  const graded = flags.graded === true;
  const collectionOnly = form.collectionOnly === true;
  const status = collectionOnly
    ? 'paused'
    : (form.collectionOnly === false
      ? 'active'
      : (text(field(editing, 'status')).toLowerCase() === 'paused' ? 'paused' : 'active'));
  const priceFields = collectionOnly
    ? { pricePkn: 0 }
    : editPriceFields(form.amount, field(editing, 'pricePkn', 'price_pkn'), form.priceTyped === true);
  const body = {
    condition: form.condition,
    language: form.language,
    quantityAvailable: form.quantity,
    foilState: form.foil,
    reverse: form.foil === 'reverse',
    firstEdition: flags.firstEd === true,
    sealed: flags.sealed === true,
    graded,
    gradingCompany: graded ? text(form.company) : null,
    grade: graded ? text(form.grade) : null,
    certificationId: graded ? text(form.cert) : null,
    shippingAvailable: collectionOnly ? false : flags.shipping !== false,
    sellerComment: text(form.comment),
    status,
    ...priceFields,
  };
  if (form.sendLocation) body.location = form.location || '';
  if (form.showSigned) body.signed = flags.signed === true;
  if (form.showAltered) body.altered = flags.altered === true;
  if (form.sellerUid) body.sellerUid = form.sellerUid;
  const acquiredAt = text(form.acquiredAt);
  if (acquiredAt) body.acquiredAt = acquiredAt;
  return body;
}

/** The most copies one listing may hold: the sell form's own quantity ceiling. */
export const LISTING_MAX_COPIES = 99;

/**
 * '' when this price and copy count can be listed, else the sentence every sell
 * surface shows. `amount` is PKN already, from the caller's own conversion.
 * Collection-only (`paused`, not for sale) items allow price 0.
 */
export function listingAskProblem(amount, quantity, options = {}) {
  const copies = Number.parseInt(quantity, 10);
  const collectionOnly = options?.collectionOnly === true;
  if (!collectionOnly && (!Number.isFinite(amount) || amount <= 0)) {
    return 'Enter a valid price and quantity.';
  }
  if (!Number.isSafeInteger(copies) || copies < 1 || copies > LISTING_MAX_COPIES) return 'Enter a valid price and quantity.';
  return '';
}

/**
 * The POST body of a new listing, as the sell form's `createListing` call wants
 * it. The desk's "List yours" form and the Quick Sell dialog both list through
 * this, so the checks, the unit conversion and the body have one owner.
 *
 * What a surface has no control for takes the desk form's own default: no
 * `signed`, no sealed / graded / photos, `reserveAvailable` and `nftAvailable`
 * off, the Pokoin target on and CardTrader off unless the seller says otherwise.
 * `sellerComment` is the public line under a listing and never a private note: a
 * Quick Sell note to a buyer goes on the order, not here.
 */
export function listingCreateBody(form = {}) {
  const flags = form.flags || {};
  const graded = flags.graded === true;
  const collectionOnly = form.collectionOnly === true;
  const body = {
    cardId: text(form.cardId),
    sellerName: text(form.sellerName),
    sellerCountry: text(form.sellerCountry),
    shipFromCountry: text(form.sellerCountry),
    sellerReputationLabel: 'New',
    targets: {
      pokoin: form.targets?.pokoin !== false,
      cardtrader: collectionOnly ? false : form.targets?.cardtrader === true,
    },
    condition: text(form.condition),
    language: text(form.language),
    pricePkn: collectionOnly ? 0 : form.amount,
    quantityAvailable: Number.parseInt(form.quantity, 10),
    signed: false,
    reverse: form.foil === 'reverse',
    firstEdition: flags.firstEd === true,
    foilState: text(form.foil) || 'standard',
    sealed: flags.sealed === true,
    graded,
    gradingCompany: graded ? text(form.company) : null,
    grade: graded ? text(form.grade) : null,
    certificationId: graded ? text(form.cert) : null,
    shippingAvailable: collectionOnly ? false : flags.shipping !== false,
    reserveAvailable: false,
    nftAvailable: false,
    sellerComment: text(form.comment),
    location: text(form.location),
    source: 'pokoin_user_listing',
    cardName: text(form.cardName),
    cardImageUrl: text(form.cardImageUrl),
    setName: text(form.setName),
    collectorNumber: text(form.collectorNumber),
    marketplaceGame: text(form.marketplaceGame || form.game),
  };
  if (!body.marketplaceGame) delete body.marketplaceGame;
  if (collectionOnly) body.status = 'paused';
  const acquiredAt = text(form.acquiredAt);
  if (acquiredAt) body.acquiredAt = acquiredAt;
  return body;
}

/** The group id of one listing; `memberships` is the store's Map or the server's pairs. */
export function pricingGroupOf(memberships, listingId) {
  const id = text(listingId);
  if (!id) return '';
  if (memberships instanceof Map) return text(memberships.get(id));
  for (const pair of memberships || []) {
    if (Array.isArray(pair) && text(pair[0]) === id) return text(pair[1]);
  }
  return '';
}

/** A strategy's own name, in the seller's currency; '' when the id is not one. */
export function strategyNameOf(strategies, id, ctx) {
  const strategy = (strategies || []).find((entry) => text(entry?.id) === text(id));
  return strategy ? text(localizeStrategyName(strategy.name, ctx)) : '';
}

/**
 * What the drawer's Pricing menu shows as chosen: the listing's group with
 * its strategy, or the price the seller typed.
 */
export function pricingMenuLabel({ memberships, groups, strategies, listingId, ctx } = {}) {
  const group = (groups || []).find((entry) => text(entry?.id) === pricingGroupOf(memberships, listingId));
  if (!group) return 'Custom price';
  const name = text(group.name) || 'Group';
  const strategy = strategyNameOf(strategies, group.strategyId, ctx);
  return `Group: ${name}${strategy ? ` · ${strategy}` : ''}`;
}

/**
 * The menu's entries in order: the seller's own price, every group with the
 * strategy it prices by, every strategy on its own, then "New strategy…".
 */
export function pricingMenuEntries({ groups, strategies, ctx } = {}) {
  const entries = [{ kind: 'custom', id: '', label: 'Custom price' }];
  for (const group of groups || []) {
    const id = text(group?.id);
    if (!id) continue;
    const name = text(group.name) || 'Group';
    const strategy = strategyNameOf(strategies, group.strategyId, ctx);
    entries.push({
      kind: 'group',
      id,
      name,
      strategyId: text(group.strategyId),
      label: `Group ${name}${strategy ? ` · ${strategy}` : ''}`,
    });
  }
  for (const strategy of strategies || []) {
    const id = text(strategy?.id);
    if (!id) continue;
    const name = strategyNameOf(strategies, id, ctx) || 'Strategy';
    entries.push({ kind: 'strategy', id, name, label: name });
  }
  entries.push({ kind: 'separator', id: '', label: '' });
  entries.push({ kind: 'new', id: '', label: 'New strategy…' });
  return entries;
}

/**
 * Whether a menu row is the one in force: "Custom price" when the seller picked
 * it or nothing prices the listing at all, every other entry only by its own id
 * — so an entry without one, like "New strategy…", is an action and never reads
 * as chosen.
 */
export function pricingEntryChosen({ entry, picked = null, inGroup = false } = {}) {
  if (entry?.kind === 'custom') return picked ? picked.kind === 'custom' : !inGroup;
  return Boolean(entry?.id) && text(picked?.id) === text(entry.id);
}

/**
 * The dry run of one listing under the picked group or strategy: the group's
 * strategy prices it, and it joins the group only on save. Null when there is
 * nothing to check (a typed price, or a group with no strategy).
 */
export function pricingDryRunBody(choice, groups, listingId) {
  const id = text(listingId);
  const kind = text(choice?.kind);
  if (!id || (kind !== 'group' && kind !== 'strategy')) return null;
  const strategyId = kind === 'strategy'
    ? text(choice.id)
    : text((groups || []).find((entry) => text(entry?.id) === text(choice.id))?.strategyId);
  if (!strategyId) return null;
  return { strategyId, listingIds: [id], dryRun: true };
}

/**
 * The price a dry run gives this listing. An empty plan with `unchanged` set
 * means the price is already what the strategy says, so it stays; `noComp`
 * leaves no price at all, which the editor says outright.
 */
export function pricingDryRunPrice(answer, current = null) {
  const plan = Array.isArray(answer?.plan) ? answer.plan : [];
  const target = number(plan[0]?.target);
  if (target != null && target > 0) return target;
  if (Number(answer?.unchanged) > 0) return number(current);
  return null;
}

/**
 * The calls one "Save changes" click makes, in order: the listing PATCH first
 * (it carries the price only for a typed price — a group or strategy sets it),
 * then the pricing step. A group takes the listing in, then prices it as the
 * pricer pop-up does; a strategy only prices it.
 */
export function pricingSavePlan(choice, listingId) {
  const kind = text(choice?.kind) || 'custom';
  const steps = [{ call: 'patch', priceInPatch: kind === 'custom' }];
  const id = text(listingId);
  const picked = text(choice?.id);
  if (!id || !picked) return steps;
  if (kind === 'group') {
    steps.push({ call: 'saveGroup', body: { groupId: picked, add: [id] } });
    steps.push({ call: 'apply', body: { groupId: picked, listingIds: [id] } });
  } else if (kind === 'strategy') {
    steps.push({ call: 'apply', body: { strategyId: picked, listingIds: [id] } });
  }
  return steps;
}

/** The menu's "Custom price" entry: the seller's own number, no rule behind it. */
export const CUSTOM_PRICING = { kind: 'custom', id: '', name: 'Custom price', label: 'Custom price' };

/**
 * What the menu follows once the seller put their own number in the price
 * field, or took a quote: theirs, whether the rule was picked in this edit or
 * the listing only sits in a group the store has. With nothing behind the price
 * there is nothing to leave, and the menu already reads "Custom price" then.
 */
export function ownPriceChoice({ picked = null, inGroup = false } = {}) {
  return picked || inGroup ? CUSTOM_PRICING : null;
}

/**
 * The editor's fields as one snapshot, with the price in PKN. The form lists
 * in the seller's currency, so comparing the typed string would call every
 * currency flip an edit, and a row opened and never touched would look dirty.
 */
export function listingFormState(form = {}) {
  const flags = form.chips || {};
  return {
    pricePkn: number(form.pricePkn),
    qty: text(form.qty),
    condition: text(form.condition),
    language: text(form.language),
    foil: text(form.foil),
    comment: text(form.comment),
    company: text(form.company),
    grade: text(form.grade),
    cert: text(form.cert),
    firstEd: flags.firstEd === true,
    sealed: flags.sealed === true,
    graded: flags.graded === true,
    shipping: flags.shipping === true,
    signed: flags.signed === true,
    altered: flags.altered === true,
    photos: Array.isArray(form.photos) ? form.photos.join('|') : text(form.photos),
    pricing: Boolean(form.pricing),
    acquiredAt: text(form.acquiredAt),
    collectionOnly: form.collectionOnly === true,
  };
}

/**
 * Whether the seller changed anything since the row came in. `baseline` is a
 * `listingFormState` snapshot taken after the form's own conversion.
 */
export function listingFormEdited(baseline, current) {
  if (!baseline) return false;
  const next = listingFormState(current);
  for (const [key, value] of Object.entries(next)) {
    if (baseline[key] !== value) return true;
  }
  return false;
}

/**
 * What the editor clears when it moves to another row. The drawer keeps its
 * form mounted across a switch, so anything not taken from the new row would
 * be saved onto it — the previous row's photos above all.
 */
export function rowEditorReset(offer = null) {
  const photos = Array.isArray(offer?.photoUrls) ? offer.photoUrls.slice(0, MAX_LISTING_PHOTOS) : [];
  return { photos, ownLocation: null, stockBoxes: [], stockReady: false, boxTouched: false, priceTyped: false };
}

/**
 * Whether the PATCH carries a price. A chosen group or strategy prices the
 * listing itself, so a number typed before the pick must not go with it.
 */
export function patchCarriesPrice(choice, priceTyped) {
  const kind = text(choice?.kind);
  if (kind && kind !== 'custom') return false;
  return priceTyped === true;
}

/**
 * A dry-run answer only counts while it is the newest one for this row: after
 * a switch or another pick, the answer still in flight would overwrite a price
 * the seller has since chosen.
 */
export function pricingAnswerCounts({ token, latest, listingId, currentId } = {}) {
  const run = number(token);
  return run != null && run === number(latest) && text(listingId) === text(currentId);
}

/**
 * The price the field shows for a menu entry: a group or strategy has none of
 * its own (its dry run fills it in), and the seller's own price goes back to
 * what the listing has, because a rule's preview was never their number.
 */
export function pricingFieldPkn(choice, originalPkn) {
  return text(choice?.kind) === 'custom' ? number(originalPkn) : null;
}

/** What a 200 answer says about the CardTrader side: its error, or nothing. */
export function cardtraderWarning(answer) {
  const pushed = answer?.cardtrader;
  if (!pushed || typeof pushed !== 'object' || pushed.ok !== false) return '';
  return text(pushed.error) || 'CardTrader push failed.';
}

/**
 * What one "Save changes" click leaves behind: the row the board writes — the
 * PATCH answer, because the listing saved even when the pricing step after it
 * did not — the note for the board's action line, and whether the editor keeps
 * itself open.
 */
export function listingSaveOutcome({ saved = null, pricedPkn = null, pricingFailed = '' } = {}) {
  const found = saved && (saved.id ? saved : saved.listing) || null;
  const row = found && pricedPkn != null ? { ...found, pricePkn: pricedPkn } : found;
  const failed = text(pricingFailed);
  return { row, note: cardtraderWarning(saved), pricingFailed: failed, keepOpen: Boolean(failed) };
}

/**
 * The board node of one listing, by its id: what the row looked like when the
 * drawer opened is gone after a switch or a re-render, so the board asks for
 * the node by id at the moment it needs it (focus back on close).
 */
export function listingRowNode(nodes, id) {
  const want = text(id);
  if (!want) return null;
  for (const node of nodes || []) {
    if (text(node?.dataset?.listingId) === want) return node;
  }
  return null;
}

/**
 * Whether the drawer is about to lose edits the seller has not saved. Another
 * row and closing the panel both lose them; opening the row it already shows,
 * or losing a clean form, does not — so the same rule answers for a switch and
 * a close, and the two can never ask differently.
 */
export function dropsUnsavedEdits({ dirty, openId, nextId = '' } = {}) {
  return dirty === true && text(openId) !== '' && text(nextId) !== text(openId);
}

/** The drawer's two chip rows: what the card is, and what the listing offers. */
export function drawerChipSplit(chips = []) {
  const offered = ['sealed', 'shipping'];
  const list = Array.isArray(chips) ? chips : [];
  return {
    property: list.filter((chip) => !offered.includes(text(chip?.key))),
    listing: list.filter((chip) => offered.includes(text(chip?.key))),
  };
}

/**
 * Build a minimal PATCH body for bulk-editing selected inventory listings.
 * Every field defaults to `'keep'` (omitted from the patch) so untouched
 * properties on each listing stay as they are.
 */
export function buildBulkEditPatch(form = {}) {
  const patch = {};
  const status = text(form.status);
  if (status === 'active' || status === 'paused') patch.status = status;

  const condition = text(form.condition);
  if (condition && condition !== 'keep') patch.condition = condition;

  const language = text(form.language);
  if (language && language !== 'keep') patch.language = language;

  const foil = text(form.foilState);
  if (foil && foil !== 'keep') {
    patch.foilState = foil;
    patch.reverse = foil === 'reverse';
  }

  const locMode = text(form.locationMode);
  if (locMode === 'set') {
    patch.location = text(form.location);
  } else if (locMode === 'clear') {
    patch.location = '';
  }

  const qtyText = text(form.quantity);
  if (qtyText) {
    const qty = Number.parseInt(qtyText, 10);
    if (Number.isSafeInteger(qty) && qty >= 1 && qty <= LISTING_MAX_COPIES) {
      patch.quantityAvailable = qty;
    }
  }

  for (const key of ['firstEdition', 'signed', 'altered', 'sealed']) {
    const val = text(form[key]);
    if (val === 'on') patch[key] = true;
    else if (val === 'off') patch[key] = false;
  }

  const commentMode = text(form.commentMode);
  if (commentMode === 'set') {
    patch.sellerComment = text(form.sellerComment);
  } else if (commentMode === 'clear') {
    patch.sellerComment = '';
  }

  return patch;
}

/**
 * Apply a bulk edit or bulk unlist answer to the board's live listing rows in
 * one pass, keeping untouched row object references stable.
 */
export function applyBulkEditedRows(rows, updated = [], removedIds = []) {
  const list = Array.isArray(rows) ? rows : [];
  const byId = new Map();
  for (const saved of updated || []) {
    const id = text(saved?.id);
    if (id) byId.set(id, saved);
  }
  const removed = new Set((removedIds || []).map((id) => text(id)).filter(Boolean));
  if (!byId.size && !removed.size) return list;
  let changed = false;
  const next = [];
  for (const row of list) {
    const id = text(row?.id);
    if (removed.has(id)) {
      changed = true;
      continue;
    }
    const patch = byId.get(id);
    if (patch) {
      changed = true;
      next.push({ ...row, ...patch });
    } else {
      next.push(row);
    }
  }
  return changed ? next : list;
}

const BULK_CT_FACET_KEYS = [
  'condition',
  'language',
  'foilState',
  'reverse',
  'firstEdition',
  'signed',
  'altered',
  'graded',
];

/**
 * Canonical client chunk size for `PATCH /api/marketplace-listings?action=bulk`:
 * CardTrader-synced facet mutations run synchronous per-listing CardTrader checks
 * on the server, so chunk at 20 to stay well under HTTP gateway timeouts; status,
 * unlist, location, qty, and comment patches run purely in Postgres and chunk at 200.
 */
export function bulkPatchChunkSize(patch = {}) {
  if (patch && typeof patch === 'object') {
    for (const key of BULK_CT_FACET_KEYS) {
      if (Object.prototype.hasOwnProperty.call(patch, key)) return 20;
    }
  }
  return 200;
}

/** Human-readable status sentence after a bulk edit or bulk delete run. */
export function bulkEditSummaryLine({ updated = 0, removed = 0, failed = 0 } = {}) {
  const parts = [];
  if (removed > 0) parts.push(`${removed} ${removed === 1 ? 'listing' : 'listings'} removed.`);
  if (updated > 0) parts.push(`${updated} ${updated === 1 ? 'listing' : 'listings'} updated.`);
  if (failed > 0) parts.push(`${failed} could not be changed.`);
  return parts.join(' ');
}

/** Concise error summary for partial bulk failures, surfacing distinct server reasons. */
export function bulkFailureLine(failed = []) {
  const list = Array.isArray(failed) ? failed : [];
  if (!list.length) return '';
  const reasons = [...new Set(list.map((entry) => text(entry?.error)).filter(Boolean))];
  const head = `${list.length} ${list.length === 1 ? 'listing' : 'listings'} failed (kept selected).`;
  if (!reasons.length) return head;
  const shown = reasons.slice(0, 2).join(' · ');
  return `${head} ${shown}`;
}

// ── Bulk edit inside the selection bar ──────────────────────────────────────

function rowCondition(row) {
  return normalizeConditionGrade(field(row, 'condition')) || 'NM';
}

function rowLanguage(row) {
  return text(field(row, 'language')).toUpperCase();
}

/** Finish token the bar's select uses: standard · reverse · foil. */
function rowFinish(row) {
  const foil = text(field(row, 'foilState')).toLowerCase();
  if (foil) return foil;
  return row?.reverse === true ? 'reverse' : 'standard';
}

function rowQuantity(row) {
  return number(field(row, 'quantityAvailable')) ?? 0;
}

/** The one location a row has, as its own cell shows it. */
function rowLocationValue(row) {
  return rowLocationText(row);
}

function rowStatusValue(row) {
  return text(field(row, 'status')).toLowerCase() || 'active';
}

function rowComment(row) {
  return text(field(row, 'sellerComment'));
}

/** Off sale in the server's own sense: such a row is never pushed to CardTrader. */
const OFF_SALE_STATUSES = ['paused', 'inactive', 'sold_out'];

/**
 * Whether CardTrader stocks the row once this patch is written. The server asks the
 * row it saved, not the one it read (`facets_to_push`, `cardtrader_edit`), so a
 * staged Status is part of the answer: a sold-out listing staged Live goes back.
 */
function rowOnSaleAfter(row, patch) {
  const status = text(patch?.status) || rowStatusValue(row);
  const qty = patch?.quantityAvailable === undefined ? rowQuantity(row) : number(patch.quantityAvailable) ?? 0;
  return !OFF_SALE_STATUSES.includes(status) && qty > 0;
}

/** Canonical token a row holds for a bulk field — the value the Keep hint compares. */
const SUMMARY_TOKEN = Object.freeze({
  condition: rowCondition,
  language: rowLanguage,
  foilState: rowFinish,
  quantityAvailable: rowQuantity,
  location: rowLocationValue,
  status: rowStatusValue,
  sellerComment: rowComment,
});

/** The same token as the bar prints it. */
function summaryLabel(key, token) {
  if (key === 'foilState') return { standard: 'Standard', reverse: 'Reverse', foil: 'Foil' }[token] || 'Standard';
  if (key === 'status') return { active: 'Live', paused: 'Paused', inactive: 'Cancelled', sold_out: 'Sold out' }[token] || token.toUpperCase();
  if (key === 'quantityAvailable') return String(token);
  if (key === 'location') return token || '—';
  return String(token || '');
}

/**
 * What the selection holds for one bulk field, so "Keep" can say so. `value` is
 * the shared label; `mixed` is true when rows disagree — a row missing the field
 * counts as its default, so a gap reads as a disagreement, never as one value.
 * An empty selection is neither: `{ count: 0, mixed: false, value: '' }`.
 */
export function selectionFieldSummary(rows, key) {
  const read = SUMMARY_TOKEN[key];
  const list = (Array.isArray(rows) ? rows : []).filter(Boolean);
  if (!read || !list.length) return { count: list.length, mixed: false, value: '' };
  let label = null;
  for (const row of list) {
    const next = summaryLabel(key, read(row));
    if (label === null) label = next;
    else if (label !== next) return { count: list.length, mixed: true, value: '' };
  }
  return { count: list.length, mixed: false, value: label || '' };
}

/** True when this row already holds one staged value (nothing left to write). */
function rowHoldsPatchValue(row, key, value) {
  switch (key) {
    case 'condition': {
      const grade = normalizeConditionGrade(value);
      return grade ? rowCondition(row) === grade : text(field(row, 'condition')) === text(value);
    }
    case 'language': return rowLanguage(row) === text(value).toUpperCase();
    case 'foilState': return rowFinish(row) === text(value).toLowerCase();
    case 'reverse': return (field(row, 'reverse') === true) === (value === true);
    case 'quantityAvailable': return rowQuantity(row) === number(value);
    case 'location': return rowLocationValue(row) === text(value);
    case 'status': return rowStatusValue(row) === text(value).toLowerCase();
    case 'sellerComment': return rowComment(row) === text(value);
    case 'firstEdition':
    case 'signed':
    case 'altered':
    case 'sealed':
      return (field(row, key) === true) === (value === true);
    // Unknown key: assume the row differs so the patch is still delivered.
    default: return false;
  }
}

function rowHoldsPatch(row, patch) {
  for (const [key, value] of Object.entries(patch || {})) {
    if (value === undefined) continue;
    if (!rowHoldsPatchValue(row, key, value)) return false;
  }
  return true;
}

/**
 * Listing ids the bulk write actually changes, in input order: rows inside the
 * `onlyCondition` narrowing (Any or '' = no narrowing) that do not already hold
 * every staged value. The Apply-to-N number, the CardTrader count, the row
 * preview and the PATCH body all come from here.
 */
export function bulkEditTargets(rows, patch = {}, onlyCondition = '') {
  if (!Object.keys(patch || {}).some((key) => patch[key] !== undefined)) return [];
  const only = normalizeConditionGrade(onlyCondition);
  const ids = [];
  for (const row of (Array.isArray(rows) ? rows : [])) {
    if (!row) continue;
    const id = text(field(row, 'id')) || text(field(row, 'listingId'));
    if (!id) continue;
    if (only && rowCondition(row) !== only) continue;
    if (rowHoldsPatch(row, patch)) continue;
    ids.push(id);
  }
  return ids;
}

const CT_PUSH_DIRECTIONS = ['pokoin_to_ct', 'both'];
const CT_IMPORT_DIRECTIONS = ['ct_to_pokoin'];

/** Fields the server copies onto a CardTrader product: its facets (`facets_changed`)
 * plus the quantity an edit carries (`cardtrader_edit`). Sealed, location, the
 * buyer comment and a status going live are in neither list. */
const CARDTRADER_FIELDS = [
  'condition', 'language', 'foilState', 'reverse', 'firstEdition', 'signed', 'altered', 'graded', 'quantityAvailable',
];

function cardtraderSeesPatch(patch) {
  return Object.keys(patch || {}).some((key) => CARDTRADER_FIELDS.includes(key));
}

/**
 * The one true CardTrader sentence under the bulk bar (also the delete confirm).
 * `rows` are the listings this action writes — the targets of a staged edit, the
 * whole selection for a delete — and `patch` is what is staged. What the server
 * does with a linked row picks the wording:
 * - a delete, or a staged pause: its CardTrader product goes, and the destroy
 *   step reads no link direction, so this is said for every direction and for none.
 * - a staged facet or quantity: a sending link is told about it, and only for a
 *   row the write leaves on sale (an off-sale row is never pushed); a one-way
 *   import keeps the change on Pokoin.
 * - a staged field CardTrader is never told about: nothing is claimed about it.
 * - direction not known, or a write it cannot carry: the count of linked rows only.
 */
export function cardtraderBulkLine({ direction = '', rows = [], action = 'edit', patch = null } = {}) {
  const list = (Array.isArray(rows) ? rows : []).filter(Boolean);
  const linked = list.filter(cardtraderLinked);
  const n = linked.length;
  if (!n) return { kind: 'none', text: '' };
  const countOnly = () => ({
    kind: 'unknown',
    text: `${n} ${n === 1 ? 'of these is' : 'of these are'} linked to CardTrader.`,
  });
  if (action === 'delete' || OFF_SALE_STATUSES.includes(text(patch?.status))) {
    // "they" only when every listing this action writes is linked to CardTrader.
    return {
      kind: 'remove',
      text: n === list.length
        ? 'They will also be taken off CardTrader.'
        : `${n} of them will also be taken off CardTrader.`,
    };
  }
  if (!cardtraderSeesPatch(patch)) return { kind: 'none', text: '' };
  const dir = text(direction);
  if (CT_IMPORT_DIRECTIONS.includes(dir)) {
    return { kind: 'import', text: 'CardTrader link is one-way: these changes stay on Pokoin.' };
  }
  const stocked = linked.filter((row) => rowOnSaleAfter(row, patch)).length;
  if (!CT_PUSH_DIRECTIONS.includes(dir) || !stocked) return countOnly();
  return {
    kind: 'push',
    text: `Changes to ${stocked} CardTrader-linked ${stocked === 1 ? 'listing is' : 'listings are'} sent to CardTrader too.`,
  };
}
