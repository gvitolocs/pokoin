import test from 'node:test';
import assert from 'node:assert/strict';
import {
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
