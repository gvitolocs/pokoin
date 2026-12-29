import test from 'node:test';
import assert from 'node:assert/strict';
import { GAMES } from './game.js';
import { scoreGroups } from './search-score.js';
import { catalogRecall } from './suggest-pool.js';
import {
  TCG_SEARCH_PROFILES,
  clearRecentSearches,
  expandCommunityQuery,
  formatExpansionSummary,
  readRecentSearches,
  rememberRecentSearch,
  resolveTrendingChips,
  shouldFocusSearchOnSlash,
  tcgPopularChips,
  tcgSearchPlaceholder,
  tcgSearchTip,
} from './tcg-search-enhance.js';

test('every single game in market/src/game.js has a tailored community search profile', () => {
  const games = Object.values(GAMES);
  assert.ok(games.length >= 54, `expected at least 54 games, got ${games.length}`);
  for (const g of games) {
    const profile = TCG_SEARCH_PROFILES[g.id];
    assert.ok(profile, `missing TCG_SEARCH_PROFILES entry for game "${g.id}" (${g.name})`);
    assert.ok(profile.placeholder && profile.placeholder.length >= 12, `placeholder too short for ${g.id}`);
    assert.ok(profile.tip && profile.tip.length >= 12, `tip too short for ${g.id}`);
    assert.ok(Array.isArray(profile.chips) && profile.chips.length >= 4, `expected >= 4 chips for ${g.id}`);
    assert.equal(tcgSearchPlaceholder(g.id, g.name), profile.placeholder);
    assert.equal(tcgPopularChips(g.id).length, profile.chips.length);
    assert.equal(tcgSearchTip(g.id), profile.tip);
  }
});

test('One Piece card codes and community shortcuts expand cleanly without cross-game bleed', () => {
  const code = expandCommunityQuery('op5 119', 'one_piece');
  assert.equal(code.didExpand, true);
  assert.equal(code.expanded, 'OP05-119');

  const padded = expandCommunityQuery('op05 119', 'one_piece');
  assert.equal(padded.didExpand, true);
  assert.equal(padded.expanded, 'OP05-119');

  const aa = expandCommunityQuery('luffy aa', 'one_piece');
  assert.equal(aa.didExpand, true);
  assert.equal(aa.expanded, 'luffy Alternate Art');

  const g5 = expandCommunityQuery('gear 5 manga', 'one_piece');
  assert.equal(g5.didExpand, true);
  assert.equal(g5.expanded, 'Monkey.D.Luffy manga');

  // Lone 2-char token must NOT hijack mid-word typing!
  const lone = expandCommunityQuery('aa', 'one_piece');
  assert.equal(lone.didExpand, false);
  assert.equal(lone.expanded, 'aa');

  // One Piece slang must not bleed into Magic.
  const cross = expandCommunityQuery('doffy', 'magic');
  assert.equal(cross.didExpand, false);
});

test('Magic set codes, nicknames, and paired variant abbreviations expand cleanly', () => {
  assert.equal(expandCommunityQuery('mh3', 'magic').expanded, 'Modern Horizons 3');
  assert.equal(expandCommunityQuery('bob', 'magic').expanded, 'Dark Confidant');
  assert.equal(expandCommunityQuery('sad robot', 'magic').expanded, 'Solemn Simulacrum');
  assert.equal(expandCommunityQuery('sheoldred bl', 'magic').expanded, 'sheoldred Borderless');
  assert.equal(expandCommunityQuery('bl', 'magic').didExpand, false);
});

test('Yu-Gi-Oh! QCR, Starlight, staples, and set-card codes expand cleanly', () => {
  assert.equal(expandCommunityQuery('bewd', 'yugioh').expanded, 'Blue-Eyes White Dragon');
  assert.equal(expandCommunityQuery('blue eyes qcr', 'yugioh').expanded, 'Blue-Eyes White Dragon Quarter Century');
  assert.equal(expandCommunityQuery('ash', 'yugioh').expanded, 'Ash Blossom');
  assert.equal(expandCommunityQuery('lob 001', 'yugioh').expanded, 'LOB-001');
  assert.equal(expandCommunityQuery('dm girl', 'yugioh').expanded, 'Dark Magician girl');
  assert.equal(expandCommunityQuery('dm', 'yugioh').didExpand, false);
});

test('Lorcana, Riftbound, FAB, SWU, Digimon, Union Arena, Gundam, Weiss, Hololive, FF expand cleanly', () => {
  assert.equal(expandCommunityQuery('tfc', 'lorcana').expanded, 'The First Chapter');
  assert.equal(expandCommunityQuery('elsa ench', 'lorcana').expanded, 'elsa Enchanted');
  assert.equal(expandCommunityQuery('ogn 303', 'riftbound').expanded, 'OGN-303');
  assert.equal(expandCommunityQuery('ahri on', 'riftbound').expanded, 'ahri Overnumbered');
  assert.equal(expandCommunityQuery('cnc', 'flesh_and_blood').expanded, 'Command and Conquer');
  assert.equal(expandCommunityQuery('tunic cf', 'flesh_and_blood').expanded, "Fyendal's Spring Tunic Cold Foil");
  assert.equal(expandCommunityQuery('wtr 1', 'flesh_and_blood').expanded, 'WTR001');
  assert.equal(expandCommunityQuery('vader sc', 'star_wars').expanded, 'Darth Vader Showcase');
  assert.equal(expandCommunityQuery('sor', 'star_wars').expanded, 'Spark of Rebellion');
  assert.equal(expandCommunityQuery('bt1 84', 'digimon').expanded, 'BT1-084');
  assert.equal(expandCommunityQuery('jjk', 'union_arena').expanded, 'Jujutsu Kaisen');
  assert.equal(expandCommunityQuery('rx-78', 'gundam').expanded, 'Gundam');
  assert.equal(expandCommunityQuery('frieren sig', 'weiss_schwarz').expanded, 'frieren SP');
  assert.equal(expandCommunityQuery('hbp1 41', 'hololive').expanded, 'hBP01-041');
  assert.equal(expandCommunityQuery('17 037c', 'final_fantasy').expanded, '17-037C');
  assert.equal(expandCommunityQuery('dz bt1', 'vanguard').expanded, 'DZ-BT01');
});

test('Pokémon iconic nicknames expand while normal prefix typing stays untouched', () => {
  assert.equal(expandCommunityQuery('moonbreon', 'pokemon').expanded, 'Umbreon VMAX 215');
  assert.equal(expandCommunityQuery('bubble mew', 'pokemon').expanded, 'Mew ex 232');
  assert.equal(expandCommunityQuery('zard', 'pokemon').expanded, 'Charizard');
  // Normal prefix typing must not be rewritten
  assert.equal(expandCommunityQuery('pika', 'pokemon').didExpand, false);
  assert.equal(expandCommunityQuery('charizard sir', 'pokemon').didExpand, false);
});

test('formatExpansionSummary deduplicates and formats cleanly', () => {
  const res = expandCommunityQuery('bewd qcr', 'yugioh');
  assert.equal(formatExpansionSummary(res.matches), 'bewd → Blue-Eyes White Dragon · qcr → Quarter Century');
});

test('recent searches store per-game, deduplicate case-insensitively, cap at 5, and clear cleanly', () => {
  const mem = new Map();
  const storage = {
    getItem: (k) => (mem.has(k) ? mem.get(k) : null),
    setItem: (k, v) => mem.set(k, String(v)),
  };
  rememberRecentSearch('one_piece', 'Luffy Manga', storage);
  rememberRecentSearch('one_piece', 'OP05-119', storage);
  rememberRecentSearch('one_piece', 'luffy manga', storage);
  rememberRecentSearch('magic', 'Rhystic Study', storage);

  assert.deepEqual(readRecentSearches('one_piece', storage), ['luffy manga', 'OP05-119']);
  assert.deepEqual(readRecentSearches('magic', storage), ['Rhystic Study']);

  for (let i = 1; i <= 7; i += 1) {
    rememberRecentSearch('one_piece', `Query ${i}`, storage);
  }
  assert.equal(readRecentSearches('one_piece', storage).length, 5);
  assert.equal(readRecentSearches('one_piece', storage)[0], 'Query 7');

  clearRecentSearches('one_piece', storage);
  assert.deepEqual(readRecentSearches('one_piece', storage), []);
  assert.deepEqual(readRecentSearches('magic', storage), ['Rhystic Study']);
});

test('shouldFocusSearchOnSlash respects inputs, modifiers, and dialogs', () => {
  assert.equal(shouldFocusSearchOnSlash({ key: '/' }, { tagName: 'BODY' }), true);
  assert.equal(shouldFocusSearchOnSlash({ key: '/', ctrlKey: true }, { tagName: 'BODY' }), false);
  assert.equal(shouldFocusSearchOnSlash({ key: '/' }, { tagName: 'INPUT' }), false);
  assert.equal(shouldFocusSearchOnSlash({ key: '/' }, { tagName: 'TEXTAREA' }), false);
  assert.equal(shouldFocusSearchOnSlash({ key: '/' }, { tagName: 'DIV', isContentEditable: true }), false);
  assert.equal(shouldFocusSearchOnSlash({ key: '/' }, { tagName: 'DIV', closest: () => ({}) }), false);
});

test('no chip double-expands and canonical multi-word names never duplicate prefixes', () => {
  for (const [gameId, profile] of Object.entries(TCG_SEARCH_PROFILES)) {
    for (const chip of profile.chips) {
      const res = expandCommunityQuery(chip, gameId);
      assert.equal(res.didExpand, false, `chip "${chip}" in ${gameId} should not rewrite itself (got "${res.expanded}")`);
    }
  }
  assert.equal(expandCommunityQuery('Darth Vader', 'star_wars').expanded, 'Darth Vader');
  assert.equal(expandCommunityQuery('Hoshimachi Suisei', 'hololive').expanded, 'Hoshimachi Suisei');
  assert.equal(expandCommunityQuery('Dragonic Overlord', 'vanguard').expanded, 'Dragonic Overlord');
  assert.equal(expandCommunityQuery('Nezuko Kamado', 'union_arena').expanded, 'Nezuko Kamado');
  assert.equal(expandCommunityQuery('Optimus Prime', 'transformers').expanded, 'Optimus Prime');
});

test('Charizard 151 recalls exact set query first and ranks 151 printings above sibling Scarlet & Violet sets', () => {
  assert.deepEqual(catalogRecall('Charizard 151'), ['Charizard 151', 'Charizard']);
  const tcgClassic = {
    id: '1',
    name: 'Charizard',
    set: 'Pokémon TCG Classic: Charizard & Ho-Oh ex Deck',
    set_name: 'Pokémon TCG Classic: Charizard & Ho-Oh ex Deck',
    number: '003/034',
    card_number: '003/034',
  };
  const obf = {
    id: '2',
    name: 'Charizard ex',
    set: 'Obsidian Flames',
    set_name: 'Obsidian Flames',
    number: '228/197',
    card_number: '228/197',
  };
  const set151 = {
    id: '3',
    name: 'Charizard ex',
    set: '151',
    set_name: '151',
    number: '199/165',
    card_number: '199/165',
  };
  const scored = scoreGroups('Charizard 151', [
    { name: 'Charizard', printings: [tcgClassic] },
    { name: 'Charizard ex', printings: [obf, set151] },
  ], { lang: 'en' });
  assert.equal(scored.groups[0].printings[0].id, '3');
});

test('resolveTrendingChips prioritizes real daily items, deduplicates case-insensitively, and pads from fallback', () => {
  const full = resolveTrendingChips([
    { query: 'Charizard', window: '24h' },
    { query: 'charizard', window: '24h' },
    { query: 'Articuno', window: '24h' },
    { query: 'Mimikyu', window: '24h' },
    { query: 'Snorlax', window: '24h' },
    { query: 'Ultra Ball', window: '24h' },
    { query: 'Moltres', window: '24h' },
  ], 'pokemon', 5);
  assert.equal(full.hasLive, true);
  assert.equal(full.hasDaily, true);
  assert.deepEqual(full.chips.map((c) => c.query), ['Charizard', 'Articuno', 'Mimikyu', 'Snorlax', 'Ultra Ball']);
  assert.equal(full.chips.every((c) => c.live), true);

  const partial = resolveTrendingChips([
    { query: 'Luffy Manga', window: '7d' },
    { query: 'OP09', window: '7d' },
  ], 'one_piece', 5);
  assert.equal(partial.hasLive, true);
  assert.equal(partial.hasDaily, false);
  assert.equal(partial.chips.length, 5);
  assert.deepEqual(partial.chips.slice(0, 2).map((c) => c.query), ['Luffy Manga', 'OP09']);
  // Curated fallback must not re-insert "Luffy Manga" twice.
  assert.equal(partial.chips.filter((c) => c.query.toLowerCase() === 'luffy manga').length, 1);
  assert.equal(partial.chips[2].live, false);

  const empty = resolveTrendingChips([], 'magic', 5);
  assert.equal(empty.hasLive, false);
  assert.equal(empty.hasDaily, false);
  assert.deepEqual(empty.chips.map((c) => c.query), tcgPopularChips('magic').slice(0, 5));
});
