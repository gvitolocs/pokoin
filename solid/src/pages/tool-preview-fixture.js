/**
 * The fixtures the two terminal pages are looked at in development. Both pages ask for them behind `import.meta.env.DEV`,
 * and only this file is loaded when they do, so a production page never carries a made-up card.
 * Names, ids and prices here are invented.
 */

const ID = {
  charizard: '6f1c2d3e-4b5a-4c6d-8e9f-0a1b2c3d4e5f',
  pikachu: '9b8a7c6d-5e4f-4a3b-9c8d-7e6f5a4b3c2d',
  umbreon: '12345678-1234-4abc-8def-1234567890ab',
  grey: '4d3c2b1a-9f8e-4d7c-a6b5-4e3d2c1b0a99',
  lost: '7a6b5c4d-3e2f-4108-9bad-0c1d2e3f4a5b',
};

const ASK = { client: 'pokoin-cli', country: 'IE', sameCountry: true, numbers: [18, 64, 92] };
const CONNECT = {
  asked: { asked: { ...ASK, label: 'macOS', access: 'sell', days: 180, expiresInMs: 240000 }, end: '' },
  seen: { asked: { ...ASK, label: 'Linux', access: 'read', days: 90, expiresInMs: 45000 }, end: '' },
  far: { asked: { ...ASK, label: 'Windows', country: 'BR', sameCountry: false, access: 'sell', days: 30, numbers: [7, 41, 88] }, end: '' },
  done: { asked: null, end: 'approved' },
  expired: { asked: null, end: 'expired' },
};

/** Three readable lines (whole, short, gone), one that could not be checked, two that could not be read, one sold on its card page. */
const BASKET_FRAGMENT = `#${ID.charizard}x2,${ID.pikachu}x5,${ID.umbreon}x1,${ID.grey}x3,${ID.lost},oops,cardtrader:live:481203x2`;
const card = (id, name, set) => ({ cardId: id, cardName: name, setName: set });
const BASKET_FOUND = {
  [ID.charizard]: {
    offer: {
      id: ID.charizard, ...card('p-104', 'Charizard ex', 'Scarlet & Violet'), condition: 'NM', language: 'EN',
      pricePkn: 900, quantityAvailable: 4, status: 'active', sellerName: 'Nova Cards',
    },
  },
  [ID.pikachu]: {
    offer: {
      id: ID.pikachu, ...card('p-207', 'Pikachu', 'Base Set'), condition: 'LP', language: 'JP',
      pricePkn: 2450, quantityAvailable: 2, status: 'active', sellerName: 'Two-Row Toys',
    },
  },
  [ID.umbreon]: { offer: null },
  [ID.grey]: { error: true },
};

export function connectPreview(search) {
  return CONNECT[new URLSearchParams(search).get('connectPreview')] || null;
}

export function basketPreview(search) {
  return new URLSearchParams(search).get('basketPreview') ? { fragment: BASKET_FRAGMENT, found: BASKET_FOUND } : null;
}
