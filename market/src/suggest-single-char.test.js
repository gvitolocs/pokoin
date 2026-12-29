import test from 'node:test';
import assert from 'node:assert/strict';
import {
  eraPhraseAt,
  parseTypedQuery,
  printingMatchesSetFilter,
  rankNames,
  setAliasPool,
} from './suggest-rank.js';
import { liveSuggestGroups, rememberSuggestGroups, resetSuggestLive } from './suggest-live.js';
import { nameTokens } from './search-score.js';

const setTokensOf = (query) => parseTypedQuery(query).setTokens.map((token) => token.token);

/** A cached singles row: `name` printed in `set`, the shape the popup hydrates. */
function printing(id, name, set, number) {
  return {
    id,
    name,
    set,
    set_name: set,
    expansion_name: set,
    card_number: number,
    product_type: 'card',
    item_kind: 'single',
    nationality: 'western',
  };
}

function seedNBlack() {
  resetSuggestLive();
  rememberSuggestGroups([
    { name: 'N', printings: [printing('101', 'N', 'BW Black Star Promos', '91/86')] },
    { name: "N's Plan", printings: [printing('102', "N's Plan", 'Black Bolt', '218/214')] },
    { name: "Black Belt's Training", printings: [printing('103', "Black Belt's Training", 'XY', '111/121')] },
  ]);
}

const groupOrder = (groups) => groups.map((group) => group.name);

// `n black` is the card N in a black-titled set, and the same letters are one edit
// from the set title `Black Bolt`: the phrase pass used to spend the typed name.
test('a one-letter card name is never eaten by a fuzzy set phrase', () => {
  assert.equal(rankNames('n black', setAliasPool())[0].distance, 1);

  const black = parseTypedQuery('n black');
  assert.equal(black.nameQuery, 'n');
  assert.ok(setTokensOf('n black').includes('black'));

  const bolt = parseTypedQuery('n black bolt');
  assert.equal(bolt.nameQuery, 'n');
  assert.ok(setTokensOf('n black bolt').includes('black bolt'));
});

test('a mechanic letter and a set title keep their own words', () => {
  assert.deepEqual(
    [parseTypedQuery('v black bolt').nameQuery, setTokensOf('v black bolt')],
    ['v', ['black bolt']],
  );
  assert.deepEqual(
    [parseTypedQuery('charizard v black bolt').nameQuery, setTokensOf('charizard v black bolt')],
    ['charizard v', ['black bolt']],
  );
});

// D000025: a genuine set-title typo still peels, because the swallowed word is no
// token of its own — only `legendsd` is misspelled, `call of` is the title.
test('a real set typo still peels as a set phrase', () => {
  const flareon = parseTypedQuery('flareon call of legendsd');
  assert.equal(flareon.nameQuery, 'flareon');
  assert.deepEqual(setTokensOf('flareon call of legendsd'), ['call of legendsd']);
  assert.equal(parseTypedQuery('palkai call of legendsd').setTokens[0].eraId, 'Call of Legends');
});

test('the peeled set filter matches the black set, not the black-named card', () => {
  const parsed = parseTypedQuery('n black');
  assert.equal(printingMatchesSetFilter(printing('102', "N's Plan", 'Black Bolt', '218/214'), parsed), true);
  assert.equal(printingMatchesSetFilter(printing('103', "Black Belt's Training", 'XY', '111/121'), parsed), false);
});

test('n black ranks the N cards over the Black Belt printing', () => {
  seedNBlack();
  const groups = groupOrder(liveSuggestGroups('n black').groups);
  assert.equal(groups[0], 'N');
  assert.ok(groups.indexOf("N's Plan") < groups.indexOf("Black Belt's Training"), JSON.stringify(groups));
});

test('n black bolt ranks the N cards over the Black Belt printing', () => {
  seedNBlack();
  const groups = groupOrder(liveSuggestGroups('n black bolt').groups);
  assert.ok(groups.includes('N'), JSON.stringify(groups));
  assert.ok(groups.includes("N's Plan"), JSON.stringify(groups));
  assert.ok(groups.indexOf('N') < groups.indexOf("Black Belt's Training"), JSON.stringify(groups));
  assert.ok(groups.indexOf("N's Plan") < groups.indexOf("Black Belt's Training"), JSON.stringify(groups));
});

test('one-letter possessive exposes the bare head without altering longer possessives', () => {
  assert.deepEqual(nameTokens("N's Plan"), ['n', 'ns', 'plan']);
  assert.deepEqual(nameTokens("Rocket's Zapdos"), ['rockets', 'zapdos']);
  assert.deepEqual(nameTokens("Black Belt's Training"), ['black', 'belts', 'training']);

  seedNBlack();
  const groups = groupOrder(liveSuggestGroups("n's plan").groups);
  assert.equal(groups[0], "N's Plan");
});

test('a truncated set word that matches a card name still peels as the set phrase', () => {
  const parsed = parseTypedQuery('umbreon battle partner');
  assert.equal(parsed.nameQuery, 'umbreon');
  assert.deepEqual(setTokensOf('umbreon battle partner'), ['battle partner']);
});

const BW_SETS = [
  ['Noble Victories', '92/101'],
  ['Noble Victories', '101/101'],
  ['Dark Explorers', '96/108'],
  ['BW Black Star Promos', 'BW100'],
];

/** The N printings of the Black & White era, a later N, and names that only look like them. */
function seedEra() {
  resetSuggestLive();
  rememberSuggestGroups([
    {
      name: 'N',
      printings: [
        ...BW_SETS.map(([set, number], at) => printing(String(200 + at), 'N', set, number)),
        printing('210', 'N', 'Fates Collide', '105/124'),
      ],
    },
    { name: "N's Plan", printings: [printing('211', "N's Plan", 'Black Bolt', '83/86')] },
    { name: 'Black Belt', printings: [printing('212', 'Black Belt', 'Triumphant', '85/102')] },
    { name: 'Black Kyurem ex', printings: [printing('213', 'Black Kyurem ex', 'Surging Sparks', '48/191')] },
    {
      name: 'Pikachu',
      printings: [
        printing('214', 'Pikachu', 'Mysterious Treasures', '94/123'),
        printing('215', 'Pikachu', 'Evolutions', '35/108'),
      ],
    },
    {
      name: 'Umbreon V',
      printings: [
        printing('216', 'Umbreon V', 'Evolving Skies', '94/203'),
        printing('217', 'Umbreon V', 'SV Black Star Promos', '7/9'),
      ],
    },
  ]);
}

/** `set number` of every row the popup shows under `name`, in order. */
function rowsOf(query, name) {
  const group = liveSuggestGroups(query).groups.find((row) => row.name === name);
  return (group?.printings || []).map((row) => `${row.set_name} ${row.card_number}`);
}

test('an era word next to a card finds the sets of that era', () => {
  const wanted = BW_SETS.map(([set, number]) => `${set} ${number}`).sort();
  for (const query of [
    'n black', 'n black and white', 'n black & white', 'n black white', 'n bw', 'n black and',
    'black n', 'bw n', 'black and white n',
  ]) {
    seedEra();
    const rows = rowsOf(query, 'N');
    assert.deepEqual(rows.slice(0, 4).sort(), wanted, `${query}: ${JSON.stringify(rows)}`);
    assert.equal(liveSuggestGroups(query).groups[0].name, 'N', query);
  }
});

test("n black also shows N's Plan from Black Bolt, before the Black cards", () => {
  for (const query of ['n black', 'black n', 'black bolt n', 'n black bolt']) {
    seedEra();
    const order = groupOrder(liveSuggestGroups(query).groups);
    assert.ok(order.includes("N's Plan"), `${query}: ${JSON.stringify(order)}`);
    for (const black of ['Black Belt', 'Black Kyurem ex']) {
      const at = order.indexOf(black);
      assert.ok(at < 0 || at > order.indexOf("N's Plan"), `${query}: ${JSON.stringify(order)}`);
    }
  }
});

test('every two-name era reads with and, with & and without either', () => {
  for (const [name, left, right, set] of [
    ['n', 'black', 'white', 'Noble Victories'],
    ['pikachu', 'diamond', 'pearl', 'Mysterious Treasures'],
    ['mew', 'sun', 'moon', 'Unified Minds'],
    ['umbreon', 'sword', 'shield', 'Evolving Skies'],
    ['charizard', 'scarlet', 'violet', 'Obsidian Flames'],
    ['lugia', 'heartgold', 'soulsilver', 'Undaunted'],
  ]) {
    for (const joint of [' and ', ' & ', ' ']) {
      const query = `${name} ${left}${joint}${right}`;
      const parsed = parseTypedQuery(query);
      assert.equal(parsed.nameQuery, name, query);
      assert.equal(printingMatchesSetFilter(printing('1', name, set, '1/99'), parsed), true, query);
      assert.equal(printingMatchesSetFilter(printing('2', name, 'Triumphant', '1/99'), parsed),
        left === 'heartgold', query);
    }
  }
});

test('an era query lists the printings of that era first', () => {
  seedEra();
  assert.equal(rowsOf('pikachu diamond and pearl', 'Pikachu')[0], 'Mysterious Treasures 94/123');
  assert.equal(rowsOf('umbreon sword and shield', 'Umbreon V')[0], 'Evolving Skies 94/203');
});

test('a card or set that starts with an era word keeps its own reading', () => {
  for (const [query, first] of [['black belt', 'Black Belt'], ['black kyurem', 'Black Kyurem ex']]) {
    seedEra();
    assert.equal(parseTypedQuery(query).nameQuery, query);
    assert.equal(liveSuggestGroups(query).groups[0].name, first, query);
  }
  assert.deepEqual(setTokensOf('n black bolt'), ['black bolt']);
  assert.equal(eraPhraseAt(['black', 'belt'], 0), null);
  assert.equal(eraPhraseAt(['black', 'bolt'], 0), null);
  const era = eraPhraseAt(['black', 'and', 'white'], 0);
  assert.deepEqual([era.era.eraId, era.count], ['Black & White', 3]);
});
