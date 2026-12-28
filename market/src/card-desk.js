// Card desk rules shared by the React desk (pages/Card.jsx) and the Solid
// port (solid/src/pages/Card.jsx): shop sorting, Best Deal matching, the
// listing form's defaults, share helpers. No framework imports.

import { cardFromCatalogRow } from './api.js';
import { listingFoilOptions } from './listing-faces.js';
import { conditionShort } from './listing-meta.js';
import { readListingLanguageForPrint } from './exclusive-print-language.js';
import {
  defaultCardLanguage,
  getSearchLang,
  languagesForNationality,
  rewriteCatalogLang,
  searchLangFromPath,
} from './locale.js';

export const CONDITIONS = [
  { value: '', label: 'Any condition' },
  { value: 'NM', label: 'Near Mint' },
  { value: 'SP', label: 'Slightly Played' },
  { value: 'MP', label: 'Moderately Played' },
  { value: 'PL', label: 'Played' },
  { value: 'Poor', label: 'Poor' },
];

// The concrete desk condition codes a deep link may name (the '' "Any" is not a facet).
const CONDITION_CODES = CONDITIONS.map((row) => row.value).filter(Boolean);

export const LIST_LANGS = [
  'EN', 'IT', 'FR', 'DE', 'ES', 'JP', 'PT', 'NL', 'PL', 'RU', 'KO', 'ZH', 'ZHT', 'ID', 'TH', 'VI',
];

// PH-C051 N5: a card-desk deep link may carry `?condition=` / `?language=` for
// the facet it wants. `conditionTone` / `listingLanguageCode` are LENIENT — a
// partial word is enough ("NM ZZZ" reads as NM, "ENXYZ" slices to en) — so a
// raw value would reach the desk unnormalised. These map a URL token to a
// canonical desk code only on an EXACT (trimmed, case-insensitive) match
// against the desk's own CONDITION / LIST_LANGS codes; anything else is ''.
export function canonicalCondition(value) {
  const want = String(value == null ? '' : value).trim().toUpperCase();
  if (!want) return '';
  for (const code of CONDITION_CODES) if (code.toUpperCase() === want) return code;
  return '';
}
export function canonicalLanguage(value) {
  const want = String(value == null ? '' : value).trim().toUpperCase();
  if (!want) return '';
  for (const code of LIST_LANGS) if (code.toUpperCase() === want) return code;
  return '';
}

/** Listing form condition grades — display is the /conditions/*.svg chip, not emoji. */
export const MOOD_CONDS = [
  { value: 'NM', label: 'Near Mint' },
  { value: 'SP', label: 'Slightly Played' },
  { value: 'MP', label: 'Moderately Played' },
  { value: 'PL', label: 'Played' },
  { value: 'Poor', label: 'Poor' },
];

/** Best Deal condition row, Poor through Near Mint. */
export const DEAL_CONDS = [
  { value: 'Poor', label: 'Poor' },
  { value: 'PL', label: 'Played' },
  { value: 'MP', label: 'Moderately Played' },
  { value: 'SP', label: 'Slightly Played' },
  { value: 'NM', label: 'Near Mint' },
];

export function catalogPrintings(rows) {
  return (rows || []).map(cardFromCatalogRow).filter((row) => row.id);
}

export function sortOffers(rows, key) {
  const list = [...(rows || [])];
  if (key === 'price-desc') {
    list.sort((a, b) => Number(b.pricePkn || 0) - Number(a.pricePkn || 0));
  } else if (key === 'qty') {
    list.sort((a, b) => Number(b.quantityAvailable || 0) - Number(a.quantityAvailable || 0));
  } else if (key === 'seller') {
    list.sort((a, b) => String(a.sellerName || '').localeCompare(String(b.sellerName || '')));
  } else {
    list.sort((a, b) => Number(a.pricePkn || 0) - Number(b.pricePkn || 0));
  }
  return list;
}

export function offerLang(offer) {
  if (!offer) {
    return '';
  }
  return String(offer.language || '').toUpperCase();
}

export function pricedOffers(rows) {
  return [...(rows || [])]
    .filter((offer) => Number(offer.pricePkn) > 0)
    .sort((a, b) => Number(a.pricePkn || 0) - Number(b.pricePkn || 0));
}

/**
 * The card desk's price line.
 *
 * "Market price" on this page is a sold day (`sold-sales.js`), and that day can
 * be months old: a printing's facets shift (a foil label reaching its listings,
 * a language going out of print) and its line simply ends. The note beside the
 * price has to say which day the price is from, so an old sale is dated and given
 * no change at all, and a fresh one names the sale its percent is measured
 * against. `soldMarketNote`, `sold-sales.js` and `docs/MARKET.md`.
 */

/** A sold day this old is not this week's market price: the pill dates it. */
export const SOLD_PRICE_FRESH_DAYS = 7;

const NO_SOLD_PRICE_NOTE = { text: '—', empty: true, stale: false, title: 'No sold price yet' };

function isoDay(value) {
  return /^\d{4}-\d{2}-\d{2}/.test(String(value || '')) ? String(value).slice(0, 10) : '';
}

/**
 * The note pill beside "Market price". `saleDay` is the day the shown price is
 * the median of, `change` the step of that day against the sale before it
 * (`soldChangeSpan`), `today` an input so a test can fix it, and `formatDate` the
 * page's own day formatter, so the date reads like the graph's hover.
 *
 * Older than SOLD_PRICE_FRESH_DAYS: the word "sold" and the day itself, no change
 * — a bare date under "Market price" does not say what it dates, and a percent
 * beside a months-old price is read as this week's movement. Fresher: the change
 * with the sale it compares to and how many days before that sale was, so the
 * count of days cannot be read as the age of the price. A card that sold once has
 * no earlier sale to compare with.
 */
export function soldMarketNote({ saleDay = '', change = null, today = '', formatDate = (iso) => iso } = {}) {
  const day = isoDay(saleDay);
  if (!day) return NO_SOLD_PRICE_NOTE;
  const now = isoDay(today) || isoDay(new Date().toISOString());
  const age = Math.round((Date.parse(`${now}T00:00:00Z`) - Date.parse(`${day}T00:00:00Z`)) / 86400000);
  if (!now || !Number.isFinite(age)) return NO_SOLD_PRICE_NOTE;
  if (age > SOLD_PRICE_FRESH_DAYS) {
    const shown = String(formatDate(day) || '').trim() || day;
    return {
      text: `sold ${shown}`,
      day: shown,
      empty: true,
      stale: true,
      title: `Last sold ${shown} — the price beside this is that day's sold median`,
    };
  }
  const pct = Number(change?.pct);
  if (change?.fromDay && change?.toDay && Number.isFinite(pct)) {
    const gap = Math.max(1, Math.trunc(Number(change.gapDays)) || 1);
    const value = pct * 100;
    const sign = value > 0 ? '+' : '';
    return {
      text: `${sign}${value.toFixed(1)}% vs the sale ${gap} days earlier`,
      empty: false,
      stale: false,
      up: value >= 0,
      title: `Change against the sale ${gap} days before it, not over the last ${gap} days`,
    };
  }
  return { text: '—', empty: true, stale: false, title: 'No earlier sold day to compare this sale with' };
}

export function matchDeal(rows, language, condition, card = null) {
  return pricedOffers(rows).find((offer) => {
    // Same language reading as the chips (listedDealLanguages): an empty
    // CardTrader language is the print language, JA/CN/TW are JP/ZH/ZHT.
    if (language && deskOfferLanguage(offer, card) !== language) {
      return false;
    }
    // Same grades as the condition chips: LP / Lightly Played is SP.
    if (condition && moodCondition(offer) !== condition) {
      return false;
    }
    return true;
  }) || null;
}

/** Best grade with a priced offer in `language`, Near Mint first, or ''. */
export function bestDealCondition(rows, language, card = null) {
  for (let index = DEAL_CONDS.length - 1; index >= 0; index -= 1) {
    const { value } = DEAL_CONDS[index];
    if (matchDeal(rows, language, value, card)) return value;
  }
  return '';
}

/**
 * Grade the Best Deal shows: the chosen one when it is listed in this
 * language, otherwise the best grade that is, so picking a language never
 * lands on an empty deal while that language has offers.
 */
export function shownDealCondition(rows, language, wanted, card = null) {
  if (matchDeal(rows, language, wanted, card)) return wanted;
  return bestDealCondition(rows, language, card) || wanted;
}

/**
 * Next inventory slot for a box from `fetchSellerBoxSlots` boxes, or the bare
 * box when it has no slot yet. The box keeps the casing the seller picked.
 */
export function nextBoxLocation(boxes, box) {
  const name = String(box || '').trim();
  if (!name) return '';
  const key = name.toLowerCase();
  const hit = (Array.isArray(boxes) ? boxes : [])
    .find((entry) => String(entry?.box || '').trim().toLowerCase() === key);
  const slot = String(hit?.next?.slot || '');
  return /^[·•]\d/.test(slot) ? `${name}${slot}` : name;
}

export function defaultFoil(card, foils = listingFoilOptions()) {
  const hay = `${card?.rarity || ''} ${card?.name || ''} ${card?.variant || ''}`.toLowerCase();
  const allowed = new Set(foils.map((row) => row.value));
  if (allowed.has('reverse') && /\breverse\b/.test(hay)) return 'reverse';
  if (allowed.has('holo') && /\bholo\b/.test(hay)) return 'holo';
  if (allowed.has('foil') && /\bfoil\b/.test(hay)) return 'foil';
  return 'standard';
}

export function foilFromOffer(offer, card, foils = listingFoilOptions()) {
  const state = String(offer?.foilState || '').toLowerCase();
  if (foils.some((row) => row.value === state)) {
    return state;
  }
  if (offer?.reverse) {
    return 'reverse';
  }
  return defaultFoil(card, foils);
}

export function moodCondition(offer) {
  const short = conditionShort(offer?.condition) || 'NM';
  // conditionShort maps Poor → PO; the form still stores Pokoin value "Poor".
  if (short === 'PO') return 'Poor';
  return MOOD_CONDS.some((row) => row.value === short) ? short : 'NM';
}

export function offerLanguage(offer, card) {
  const raw = String(offer?.language || '').trim().toUpperCase();
  if (!raw) {
    return defaultCardLanguage(card?.nationality);
  }
  if (raw === 'JA' || raw === 'JPN') return 'JP';
  if (raw === 'CN' || raw === 'ZHS') return 'ZH';
  if (raw === 'TW') return 'ZHT';
  return raw;
}

/**
 * The language a listing counts as on the desk's chips, Best Deal and graph.
 * Same as `offerLanguage`, except that on a printing that exists in one
 * language only (`card.printLanguage`, exclusive-print-language.js) a blank or
 * EN listing reads as that print language. The sell form keeps `offerLanguage`,
 * so editing a listing never rewrites its stored language.
 */
export function deskOfferLanguage(offer, card) {
  return readListingLanguageForPrint(offerLanguage(offer, card), card?.printLanguage);
}

export function blankListingForm(card) {
  return {
    price: '',
    currency: 'PKN',
    qty: '1',
    condition: 'NM',
    language: defaultCardLanguage(card?.nationality),
    foil: defaultFoil(card),
    chips: {
      firstEd: false,
      sealed: false,
      graded: false,
      shipping: true,
      signed: false,
      altered: false,
    },
    comment: '',
    company: 'PSA',
    grade: '',
    cert: '',
  };
}

export function listingFormFromOffer(offer, card) {
  return {
    price: offer?.pricePkn != null && offer?.pricePkn !== '' ? String(offer.pricePkn) : '',
    currency: 'PKN',
    qty: String(Math.max(1, Number(offer?.quantityAvailable) || 1)),
    condition: moodCondition(offer),
    language: offerLanguage(offer, card),
    foil: foilFromOffer(offer, card),
    chips: {
      firstEd: Boolean(offer?.firstEdition),
      sealed: Boolean(offer?.sealed),
      graded: Boolean(offer?.graded),
      shipping: offer?.shippingAvailable !== false,
      // The desk's Signed / Altered chips (the inventory editor shows them).
      signed: Boolean(offer?.signed),
      altered: Boolean(offer?.altered),
    },
    comment: String(offer?.sellerComment || ''),
    company: String(offer?.gradingCompany || 'PSA'),
    grade: String(offer?.grade || ''),
    cert: String(offer?.certificationId || ''),
  };
}

/** Language chips list languages with a priced offer, like the deal. */
export function listedDealLanguages(offers, card) {
  const codes = [...new Set(pricedOffers(offers).map((row) => deskOfferLanguage(row, card)).filter(Boolean))];
  const allowed = new Set(languagesForNationality(card?.nationality, codes));
  return LIST_LANGS.filter((code) => allowed.has(code));
}

/** Grades with offers, in `language` when one is given (the chips grey out per language). */
export function listedDealConditions(offers, language = '', card = null) {
  const rows = language
    ? (offers || []).filter((row) => deskOfferLanguage(row, card) === language)
    : (offers || []);
  const present = new Set(rows.map((row) => moodCondition(row)));
  return DEAL_CONDS.filter((row) => present.has(row.value));
}

export function canUseNativeShare() {
  if (typeof navigator === 'undefined' || typeof navigator.share !== 'function') {
    return false;
  }
  const ua = String(navigator.userAgent || '');
  if (/iPhone|iPad|iPod|Android/i.test(ua)) {
    return true;
  }
  return navigator.platform === 'MacIntel' && Number(navigator.maxTouchPoints || 0) > 1;
}

export async function copyText(text) {
  if (navigator.clipboard?.writeText) {
    await navigator.clipboard.writeText(text);
    return;
  }
  const input = document.createElement('textarea');
  input.value = text;
  input.setAttribute('readonly', '');
  input.style.position = 'fixed';
  input.style.left = '-9999px';
  document.body.appendChild(input);
  input.select();
  document.execCommand('copy');
  input.remove();
}

export function cleanPath(path) {
  return String(path || '').split(/[?#]/)[0].replace(/\/$/, '') || '/';
}

/** Canonical path to replace the URL with, or '' when the router is already there. */
export function canonicalTarget(path, routerPath) {
  const here = cleanPath(routerPath || (typeof window === 'undefined' ? '' : window.location.pathname));
  const titleLang = searchLangFromPath(here) || getSearchLang();
  const next = cleanPath(rewriteCatalogLang(path, titleLang));
  if (!next || next === here) {
    return '';
  }
  return next;
}
