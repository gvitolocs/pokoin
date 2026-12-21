/**
 * The pickable rows of a suggest answer, flat: every printing keeps its English
 * name and carries the search language's name when that one differs.
 */

import { sanitizeCardName } from '../../../market/src/identity.js';

/** The search-language name, empty when it only repeats the English one. */
function localizedAgainst(printing, group, english) {
  const localized = sanitizeCardName(
    printing.localized_name
    || printing.localizedName
    || group.localized_name
    || group.localizedName
    || '',
  );
  return localized && localized.toLowerCase() !== english.toLowerCase() ? localized : '';
}

/**
 * Rows for a listbox: `isLiveStub` drops the placeholder printings, `gameId` tags
 * every row and `thumbSrc` maps a card to its thumbnail.
 */
export function flattenPickable(groups, isLiveStub, gameId = 'pokemon', thumbSrc = null) {
  const rows = [];
  for (const group of groups || []) {
    for (const printing of group.printings || []) {
      if (isLiveStub && isLiveStub(printing)) continue;
      const name = printing.name || group.name || '';
      const card = {
        id: String(printing.card_id || printing.id || ''),
        name,
        set: printing.set_name || printing.set || '',
        number: printing.collector_number || printing.number || '',
        image: printing.image || printing.cdn_image_url || printing.image_url || '',
        symbolUrl: printing.expansionSymbolUrl || printing.expansion_symbol_url || printing.symbolImageUrl || '',
        nationality: printing.nationality || '',
        expansion_nationality: printing.expansion_nationality || printing.expansionNationality || '',
        game: gameId,
      };
      if (!card.id) continue;
      rows.push({
        id: card.id,
        name: card.name,
        localizedName: localizedAgainst(printing, group, card.name),
        set: card.set,
        number: card.number,
        image: thumbSrc ? thumbSrc(card) : '',
        symbolUrl: card.symbolUrl,
        nationality: card.nationality,
        expansion_nationality: card.expansion_nationality,
        game: gameId,
      });
    }
  }
  return rows;
}
