import { knownGameId } from './game.js';
import { formatFiatFromPkn, formatPknNumber } from './pkn.js';
import { localizeStrategyName, strategyComp, strategySummary, strategyTarget } from './pricer.js';

function positive(value) {
  const number = Number(value);
  return value != null && Number.isFinite(number) && number > 0 ? number : null;
}

/**
 * Facet flags of a listing or holding, in the server's order
 * (`price_check_key`): `R` reverse holo (the foil of the other games),
 * `F` first edition, `H` foil, `G` graded, `S` signed, `A` altered.
 */
function finishFlags(row) {
  const foilState = String(row?.foilState || row?.foil_state || '').toLowerCase();
  const game = String(row?.game || row?.marketplaceGame || row?.marketplace_game || '').toLowerCase();
  const pokemon = !game || game === 'pokemon';
  const reverse = pokemon && (row?.reverse === true || foilState === 'reverse');
  const foil = row?.foil === true || foilState === 'foil' || foilState === 'holo'
    || (!pokemon && (row?.reverse === true || foilState === 'reverse'));
  return [
    [reverse, 'R'],
    [row?.firstEdition === true || row?.first_edition === true, 'F'],
    [foil, 'H'],
    [row?.graded === true, 'G'],
    [row?.signed === true, 'S'],
    [row?.altered === true, 'A'],
  ].filter(([on]) => on).map(([, flag]) => flag).join('');
}

/** Map a mobile scanner catalog prefix (`onepiece-en`, `riftbound`, `mtg`) to a Pokoin game id. */
function gameFromCatalog(raw) {
  const text = String(raw || '').trim().toLowerCase();
  if (!text) return '';
  const direct = knownGameId(text);
  if (direct) return direct;
  const head = text.split(/[-_\s/:]/)[0] || '';
  if (head === 'onepiece' || head === 'op') return 'one_piece';
  if (head === 'mtg') return 'magic';
  if (head === 'ygo') return 'yugioh';
  if (head === 'fab') return 'flesh_and_blood';
  if (head === 'dbs') return 'dragon_ball_super';
  if (head === 'swu') return 'star_wars';
  return knownGameId(head) || '';
}

/** Extract a non-pokemon game id from a catalog image path like `/card-images/riftbound/...`. */
function gameFromImageUrl(raw) {
  const match = String(raw || '').match(/\/card-images\/([a-z0-9_-]+)\//i);
  if (!match) return '';
  const candidate = match[1].toLowerCase().replace(/-/g, '_');
  return knownGameId(candidate) || '';
}

/** The game a row's card id belongs to: card ids are per game. */
export function priceGame(row, fallback = 'pokemon') {
  return (
    knownGameId(row?.marketplaceGame || row?.marketplace_game || row?.game)
    || gameFromCatalog(row?.recognition?.catalog)
    || gameFromImageUrl(row?.imageUrl || row?.cardImageUrl || row?.card_image_url)
    || knownGameId(row?.defaultsSnapshot?.game || row?.defaults_snapshot?.game)
    || knownGameId(fallback)
    || 'pokemon'
  );
}

/**
 * A listing's condition as the pricer's CardTrader condition key: Pokoin's
 * LP / HP / PO are CardTrader's SP / PL / Poor (server: `condition_key`).
 */
export function pricerCondition(raw) {
  const value = String(raw || '').trim().toUpperCase();
  if (!value) return '';
  if (['M', 'MT', 'MINT', 'NM', 'NEAR MINT'].includes(value)) return 'NM';
  if (['SP', 'LP', 'EX', 'EXCELLENT', 'SLIGHTLY PLAYED', 'LIGHTLY PLAYED'].includes(value)) return 'SP';
  if (['MP', 'GD', 'GOOD', 'MODERATELY PLAYED'].includes(value)) return 'MP';
  if (['PL', 'HP', 'PLD', 'PLAYED', 'HEAVILY PLAYED'].includes(value)) return 'PL';
  if (['PO', 'POOR', 'DMG', 'DAMAGED'].includes(value)) return 'Poor';
  return value;
}

/** One price-check item: card, condition, language and facet flags. */
export function priceCheckItem(row) {
  const flags = finishFlags(row);
  return {
    cardId: String(row?.cardId || row?.card_id || row?.blueprintId || ''),
    condition: pricerCondition(row?.condition || 'NM'),
    language: String(row?.language || '').toUpperCase(),
    reverse: flags.includes('R'),
    firstEdition: flags.includes('F'),
    foil: flags.includes('H'),
    graded: flags.includes('G'),
    signed: flags.includes('S'),
    altered: flags.includes('A'),
  };
}

/**
 * `card:CONDITION:LANGUAGE:FLAGS`, the key the price check returns a comp
 * under (server: `price_check_key`), so a reverse, graded or signed copy
 * never reads the plain copy's comp.
 */
export function priceCheckKey(row) {
  const item = priceCheckItem(row);
  return `${item.cardId}:${item.condition}:${item.language}:${finishFlags(item)}`;
}

/**
 * The price checks of `rows`, one per game: the first `limit` rows with a
 * numeric card id, grouped by `priceGame` as `[{ game, items }]`. Card ids
 * are per game, and a Riftbound or Magic card read from the Pokémon catalog
 * has no comp (or another card's).
 */
export function priceCheckGroups(rows, fallbackGame, { limit = 100 } = {}) {
  const groups = new Map();
  let count = 0;
  for (const row of rows || []) {
    if (count >= limit) break;
    const item = priceCheckItem(row);
    if (!/^\d+$/.test(item.cardId)) continue;
    count += 1;
    const id = priceGame(row, fallbackGame);
    if (!groups.has(id)) groups.set(id, []);
    groups.get(id).push(item);
  }
  return [...groups].map(([game, items]) => ({ game, items }));
}

/** A row's game's answer in per-game price checks (`{ [game]: prices }`). */
export function gamePrices(pricesByGame, row, fallbackGame) {
  return pricesByGame?.[priceGame(row, fallbackGame)] || {};
}

/**
 * One market comp as a person reads it: the stored PKN in the currency their
 * prices are shown in. PKN is printed only when PKN is that currency, or when
 * there is no rate to convert with; the amount the row carries stays PKN.
 */
export function marketAmountLabel(pkn, currency = 'PKN') {
  const amount = Number(pkn);
  if (!Number.isFinite(amount) || amount <= 0) return '';
  const code = String(currency || 'PKN').trim().toUpperCase();
  const fiat = code === 'PKN' ? '' : formatFiatFromPkn(amount, code);
  return fiat || `${formatPknNumber(amount, { maximumFractionDigits: 0 })} PKN`;
}

/**
 * Cardmarket reference for the CardTrader thin-book outlier warning:
 * prefers facet-matched Cardmarket offers from the daily/weekly/monthly DB
 * (matching condition, language, finish, and 1st edition) before falling back
 * to the un-faceted Cardmarket price guide trend.
 */
function cardmarketOutlierRef(entry, row) {
  const flags = finishFlags(row);
  const scanned = entry.sources?.cardmarketoffers;
  if (scanned && typeof scanned === 'object') {
    const keys = /[GSA]/.test(flags) ? [''] : ['CLFE', 'CLF', 'CL', 'CF', 'C'];
    for (const k of keys) {
      const vals = [positive(scanned.pro?.[k]?.pkn), positive(scanned.private?.[k]?.pkn)].filter((v) => v != null);
      if (vals.length) {
        return { pkn: Math.min(...vals), matched: k !== '', key: k };
      }
    }
  }
  const guidePkn = positive(entry.sources?.cardmarket?.trend?.[/[RH]/.test(flags) ? 'F' : '']?.pkn);
  return guidePkn != null ? { pkn: guidePkn, matched: false, key: '' } : null;
}

export function inventoryMarketValue(prices, row, source) {
  const entry = prices[priceCheckKey(row)] || prices[String(row?.cardId || row?.card_id || '')];
  if (!entry) return null;
  if (source === 'tcgplayer') {
    const quotes = (entry.tcgplayer || []).filter((quote) => positive(quote.marketPrice) != null);
    if (!quotes.length) return null;
    const values = quotes.map((quote) => Number(quote.marketPrice));
    return {
      currency: 'USD', low: Math.min(...values), high: Math.max(...values),
      title: quotes.map((quote) => `${quote.subtype || 'Standard'}: $${quote.marketPrice} (${quote.sourceTimestamp || 'date unavailable'})`).join('\n')
        + '\nTCGplayer aggregate market quotes in USD; condition is unspecified. Variants remain separate; no conversion to PKN.',
    };
  }
  if (source === 'cardmarketpro' || source === 'cardmarketprivate') {
    // Our own walk of Cardmarket's listing pages, not its guide: the guide
    // cannot say who is selling. `CLFE` is the cheapest offer agreeing with
    // this row on all four attributes; a graded, signed or altered copy is
    // one of a kind, so only the cheapest copy scanned at all answers it.
    const scanned = entry.sources?.cardmarketoffers;
    const seller = source === 'cardmarketpro' ? 'pro' : 'private';
    const key = /[GSA]/.test(finishFlags(row)) ? '' : 'CLFE';
    const offer = scanned?.[seller]?.[key];
    const value = positive(offer?.pkn);
    if (value == null) return null;
    const who = seller === 'pro' ? 'professional or powerseller' : 'private';
    const facet = key === ''
      ? `Cheapest ${who} Cardmarket offer scanned for the card, any copy`
      : `Cheapest ${who} Cardmarket offer with this card's condition, language, finish and 1st edition`;
    const other = positive(scanned?.[seller === 'pro' ? 'private' : 'pro']?.[key]?.pkn);
    const compare = other != null
      ? ` The other kind of seller asks ${formatPknNumber(other, { maximumFractionDigits: 0 })} PKN.`
      : '';
    const seen = Number(offer?.offers) > 0 ? ` ${Number(offer.offers)} ${Number(offer.offers) === 1 ? 'offer' : 'offers'} seen.` : '';
    const short = offer?.countsComplete === false ? ' The scan stopped before the last page, so this is an upper bound.' : '';
    const asOf = /^\d{4}-\d{2}-\d{2}/.test(String(scanned?.asOf || ''))
      ? ` Scanned ${String(scanned.asOf).slice(0, 10)}; kept 31 days.`
      : '';
    return { currency: 'PKN', value, title: `${facet}, as listed.${seen}${compare}${short}${asOf}` };
  }
  if (source === 'cardmarket') {
    // Cardmarket's daily price guide, and nothing else: the guide's own
    // number is its trend for this copy's finish. No guide row for the card
    // means no value, never Pokoin's ask or a sold median under a Cardmarket
    // label.
    const guide = entry.sources?.cardmarket;
    const offer = guide?.trend?.[/[RH]/.test(finishFlags(row)) ? 'F' : ''];
    const value = positive(offer?.pkn);
    if (value == null) return null;
    const asOf = /^\d{4}-\d{2}-\d{2}/.test(String(guide?.asOf || '')) ? ` Guide of ${String(guide.asOf).slice(0, 10)}.` : '';
    return {
      currency: 'PKN', value,
      title: `Cardmarket price guide trend for this card${offer?.eur != null ? ` at €${Number(offer.eur).toFixed(2)}` : ''}.${asOf}`,
    };
  }
  if (source === 'cardmarketoffers') {
    // The cheapest offer we scanned, of either kind of seller; the guide
    // cannot say who is selling. The same facet rule as the two seller chips.
    const scanned = entry.sources?.cardmarketoffers;
    const key = /[GSA]/.test(finishFlags(row)) ? '' : 'CLFE';
    const offers = [scanned?.pro?.[key], scanned?.private?.[key]].filter((offer) => positive(offer?.pkn) != null);
    if (!offers.length) return null;
    const value = Math.min(...offers.map((offer) => Number(offer.pkn)));
    const count = offers.reduce((sum, offer) => sum + (Number(offer.offers) || 0), 0);
    const seen = count > 0 ? ` ${count} ${count === 1 ? 'offer' : 'offers'} seen.` : '';
    const asOf = /^\d{4}-\d{2}-\d{2}/.test(String(scanned?.asOf || ''))
      ? ` Scanned ${String(scanned.asOf).slice(0, 10)}; kept 31 days.`
      : '';
    return {
      currency: 'PKN', value,
      title: `Cheapest scanned Cardmarket offer with this card's condition, language, finish and 1st edition, as listed.${seen}${asOf}`,
    };
  }
  if (
    source === 'cardtrader'
    || source === 'cardtraderzeroall'
    || source === 'cardtraderzeropro'
    || source === 'cardtraderzeronormal'
  ) {
    const zeroTier = source === 'cardtraderzeroall'
      ? 'all'
      : source === 'cardtraderzeropro'
        ? 'pro'
        : source === 'cardtraderzeronormal'
          ? 'normal'
          : '';
    const mapKey = zeroTier === 'all'
      ? 'ctMatchZeroAll'
      : zeroTier === 'normal'
        ? 'ctMatchZeroNormal'
        : zeroTier === 'pro'
          ? 'ctMatchZero'
          : 'ctMatch';
    const facetKey = /[GSA]/.test(finishFlags(row)) ? '' : 'CLFE';
    const matchedEntry = entry[mapKey]?.[facetKey];
    const value = zeroTier ? positive(matchedEntry?.pkn) : positive(entry.ctMatchedPkn);
    if (value == null) return null;
    const ask = zeroTier ? positive(matchedEntry?.grossPkn) : positive(entry.ctMatchedGrossPkn);
    // `ctAsOf`: when the price store was refilled (docs/PRICING.md "Price store").
    const asOf = !zeroTier && /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}/.test(String(entry.ctAsOf || ''))
      ? ` Prices of ${String(entry.ctAsOf).slice(0, 16).replace('T', ' ')} UTC.`
      : '';
    const fee = zeroTier
      ? (ask != null ? ` Net of CardTrader Zero seller fee (ask ${formatPknNumber(ask, { maximumFractionDigits: 0 })} PKN).` : '')
      : (entry.ctFee && Number.isFinite(Number(entry.ctFee.pct))
        ? ` Net of CardTrader's ${Number(entry.ctFee.pct)}% seller fee + ${Number(entry.ctFee.vatPct) || 0}% VAT${ask != null ? ` (ask ${formatPknNumber(ask, { maximumFractionDigits: 0 })} PKN)` : ''}.`
        : '');
    const offers = positive(matchedEntry?.offers);
    const offersLabel = zeroTier === 'all'
      ? 'Zero'
      : zeroTier === 'normal'
        ? 'normal'
        : entry.ctBasis === 'zero'
          ? 'Zero'
          : 'pro';
    const cmRef = cardmarketOutlierRef(entry, row);
    const cmpBase = ask ?? value;
    const cmRatio = cmRef != null && cmpBase >= 50 ? (cmpBase / cmRef.pkn) : null;
    const outlier = cmRatio != null && cmRatio >= 2.5
      ? { ratio: Math.round(cmRatio * 10) / 10, refLabel: 'CM', refPkn: cmRef.pkn }
      : null;
    const depthNote = offers != null
      ? ` ${offers} matching ${offersLabel} ${offers === 1 ? 'offer' : 'offers'} seen.`
      : '';
    const outlierNote = outlier
      ? (cmRef.matched
        ? ` Warning: ${outlier.ratio}× above Cardmarket offers (${formatPknNumber(cmRef.pkn, { maximumFractionDigits: 0 })} PKN, matched facets) — thin-book CardTrader slice.`
        : ` Warning: ${outlier.ratio}× above Cardmarket guide trend (${formatPknNumber(cmRef.pkn, { maximumFractionDigits: 0 })} PKN) — thin-book CardTrader slice.`)
      : '';
    const baseTitle = zeroTier === 'all'
      ? 'Cheapest CardTrader Zero seller (pro or normal) with the same language and finish, in this condition or better (latest daily dump).'
      : zeroTier === 'normal'
        ? 'Cheapest normal (private) CardTrader Zero seller with the same language and finish, in this condition or better (latest daily dump).'
        : zeroTier === 'pro'
          ? 'Cheapest professional CardTrader Zero seller with the same language and finish, in this condition or better (latest daily dump).'
          : entry.ctBasis === 'zero'
            ? 'Cheapest CardTrader Zero seller with the same language and finish, in this condition or better (nightly price file).'
            : 'Cheapest professional CardTrader seller with the same condition, language and finish (latest daily dump).';
    return {
      currency: 'PKN', value,
      // The CardTrader ask, shown under the net so the two are never confused.
      askPkn: ask != null && Math.round(ask) !== Math.round(value) ? ask : null,
      offers,
      offersLabel,
      outlier,
      title: baseTitle + fee + depthNote + outlierNote + asOf,
    };
  }
  const native = positive(entry.pokoinCheapestPkn);
  const sold = positive(entry.soldMedianPkn);
  const value = native ?? sold;
  return value == null ? null : {
    currency: 'PKN', value,
    title: native != null ? 'Cheapest active Pokoin listing.' : 'CardTrader 30-day inferred-sale median; no active Pokoin listing.',
  };
}

/**
 * Target price of one personal user pricing strategy against the row's price-check entry.
 * Uses the exact same `strategyComp` + `strategyTarget` rules as the server pricer.
 */
export function inventoryStrategyValue(prices, row, strategy, ctx) {
  if (!strategy || typeof strategy !== 'object') return null;
  const entry = prices?.[priceCheckKey(row)] || prices?.[String(row?.cardId || row?.card_id || '')];
  if (!entry) return null;
  const compPkn = strategyComp(entry, strategy);
  if (compPkn == null) return null;
  const targetPkn = strategyTarget(compPkn, strategy);
  if (targetPkn == null) return null;
  const name = localizeStrategyName(strategy.name, ctx) || 'Strategy';
  const summary = strategySummary(strategy, ctx);
  const baseLine = `Base comp: ${formatPknNumber(compPkn, { maximumFractionDigits: 2 })} PKN`;
  return {
    currency: 'PKN',
    value: targetPkn,
    askPkn: Math.round(compPkn * 100) !== Math.round(targetPkn * 100) ? compPkn : null,
    askPrefix: 'base',
    title: [name, summary, baseLine].filter(Boolean).join(' · '),
  };
}

export function inventoryMarketLabel(value, currency = 'PKN') {
  if (!value) return '—';
  if (value.currency === 'USD') {
    const format = (amount) => new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD' }).format(amount);
    return `${format(value.low)}${value.high !== value.low ? `–${format(value.high)}` : ''} USD`;
  }
  return marketAmountLabel(value.value, currency) || '—';
}
