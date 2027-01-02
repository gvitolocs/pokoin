/**
 * Reads the list `/api/deck-cards` serves (written by
 * `pokoin-rust/apps/api/src/jobs/deck_card_facts/pack.rs`, which says what each
 * field means) into the cards `buildDeckIndex` takes.
 *
 * Printings stay in the shared columns: a card makes its own list, and its
 * picture's path, when somebody asks for them. Magic has 100,000 printings and
 * a page shows a few dozen cards.
 */

import { c1Slug, decodeC1, isC1 } from '../compact.js';

const IMAGE_END = '_homepage.webp';
const NO_COLORS = Object.freeze([]);
const NO_STATS = Object.freeze({});

/** The key of a card that was sent without one. */
export function nameKey(name) {
  return String(name).replace(/[^A-Za-z0-9]+/g, '').toLowerCase();
}

/** A picture's path from its code, e.g. `~-foil` -> `one-piece/10_nami-foil_homepage.webp`. */
export function imagePath(code, folder, id, name) {
  if (!code) return '';
  const rest = code.slice(1);
  if (code[0] === '=') return rest;
  return `${folder}${id / 2}_${code[0] === '~' ? c1Slug(name) : ''}${rest}${IMAGE_END}`;
}

// No private fields: Solid may hand a card out behind a proxy, which cannot reach them.
class DeckCard {
  constructor(row, list, from) {
    this._list = list;
    this._from = from;
    this._count = row.n;
    this.key = row.key ?? nameKey(row.name);
    this.name = row.name;
    this.kind = row.kind;
    this.cost = row.cost ?? null;
    this.colors = row.colors ?? NO_COLORS;
    this.stats = row.stats ?? NO_STATS;
    this.cardId = String(list.printings.id[from]);
    this.number = list.printings.number[from] ?? '';
    this.set = list.printings.set[from];
  }

  _image(at) {
    const { id, image } = this._list.printings;
    return imagePath(image[at], this._list.images, id[at], this.name);
  }

  get image() {
    return this._image(this._from);
  }

  /** Ids only, for lookups: no pictures are worked out. */
  get printingIds() {
    return this._list.printings.id.slice(this._from, this._from + this._count).map(String);
  }

  /** `[cardId, number, set, image]` of every printing, the leading one first. */
  get printings() {
    const { id, number, set } = this._list.printings;
    const out = [];
    let last = '';
    for (let i = this._from; i < this._from + this._count; i += 1) {
      last = number[i] ?? last;
      out.push([String(id[i]), last, set[i], this._image(i)]);
    }
    return out;
  }
}

/** The ids of a card's printings, whichever way the card was made. */
export function printingIdsOf(card) {
  return card.printingIds
    ?? (card.printings || []).map((pr) => String((Array.isArray(pr) ? pr[0] : pr?.cardId) ?? ''));
}

/** The served document as `{ game, version, count, cards }`. A game without a list has no cards. */
export function unpackDeckCards(document) {
  const list = isC1(document) ? decodeC1(document) : document;
  if (!list || !Array.isArray(list.cards)) throw new Error('Not a deck card list');
  const { game = '', version = '', printings } = list;
  let from = 0;
  const cards = !printings ? [] : list.cards.map((row) => {
    const card = new DeckCard(row, list, from);
    from += row.n;
    return card;
  });
  return { game, version, count: cards.length, cards };
}
