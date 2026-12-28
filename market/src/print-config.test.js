import test from 'node:test';
import assert from 'node:assert/strict';
import { defaultTrendLanguage } from './listing-languages.js';
import {
  PRINT_STORAGE_KEY,
  gamePrintConfig,
  inferSatellitePrintBucket,
  matchesGamePrint,
  printBadgeForGame,
  printChipLabel,
  printLangToListingCode,
  printOptionMeta,
  printOptionsForGame,
} from './print-config.js';

let fresh = 0;

/** A localStorage the test can read back, plus a locale module that saw it at import. */
async function localeWith(seed = {}) {
  const values = new Map(Object.entries(seed));
  const saved = globalThis.localStorage;
  globalThis.localStorage = {
    getItem: (key) => (values.has(String(key)) ? values.get(String(key)) : null),
    setItem: (key, value) => values.set(String(key), String(value)),
    removeItem: (key) => values.delete(String(key)),
  };
  fresh += 1;
  const locale = await import(`./locale.js?print-config-${fresh}`);
  return { locale, values, restore: () => { globalThis.localStorage = saved; } };
}

test('only the six games whose catalogue records print editions get a chip', () => {
  const enabled = Object.fromEntries(['pokemon', 'one_piece', 'riftbound', 'yugioh', 'dragon_ball_super', 'weiss_schwarz']
    .map((id) => [id, gamePrintConfig(id).mode]));
  assert.deepEqual(enabled, {
    pokemon: 'blueprint',
    one_piece: 'hybrid',
    riftbound: 'listing',
    yugioh: 'blueprint',
    dragon_ball_super: 'listing',
    weiss_schwarz: 'blueprint',
  });
  for (const id of ['magic', 'lorcana', 'digimon', 'flesh_and_blood', 'vanguard', 'star_wars', 'hololive', 'union_arena', '']) {
    assert.equal(gamePrintConfig(id), null, `${id} has no print-edition chip`);
    assert.deepEqual(printOptionsForGame(id), []);
  }
});

test('a satellite slug is the game it stands for', () => {
  assert.equal(gamePrintConfig('one-piece')?.mode, 'hybrid');
  assert.equal(gamePrintConfig('Weiss Schwarz')?.badgeLabel, 'Print');
});

test('each game names its editions in its own words', () => {
  const codes = (id) => printOptionsForGame(id).map((item) => item.code);
  assert.deepEqual(codes('pokemon'), ['all', 'western', 'japanese', 'chinese']);
  assert.deepEqual(codes('weiss_schwarz'), ['all', 'western', 'japanese']);
  assert.deepEqual(codes('yugioh'), ['all', 'western', 'japanese']);
  assert.deepEqual(codes('one_piece'), ['all', 'western', 'japanese', 'chinese']);
  assert.deepEqual(codes('dragon_ball_super'), ['all', 'western', 'japanese']);
  assert.deepEqual(codes('riftbound'), ['all', 'western', 'chinese']);

  const label = (id, code) => printOptionMeta(id, code).label;
  assert.equal(label('pokemon', 'western'), 'Western print');
  assert.equal(label('weiss_schwarz', 'western'), 'English print');
  assert.equal(label('one_piece', 'japanese'), 'Japanese print');
  assert.equal(label('yugioh', 'western'), 'TCG');
  assert.equal(label('yugioh', 'japanese'), 'OCG');
  assert.equal(label('riftbound', 'chinese'), 'Chinese print');

  const tag = (id, code) => printOptionMeta(id, code).tag;
  assert.equal(tag('pokemon', 'chinese'), 'ZH');
  assert.equal(tag('weiss_schwarz', 'western'), 'EN');
  assert.equal(tag('yugioh', 'western'), 'TCG');
  assert.equal(tag('yugioh', 'japanese'), 'OCG');
  assert.equal(tag('one_piece', 'japanese'), 'JP');
});

test('every option carries the flag its dropdown row paints', () => {
  for (const id of ['pokemon', 'one_piece', 'riftbound', 'yugioh', 'dragon_ball_super', 'weiss_schwarz']) {
    for (const item of printOptionsForGame(id)) {
      if (item.code === 'all') {
        assert.equal(item.flag, undefined, `${id}: All prints keeps the globe`);
        continue;
      }
      assert.ok(['euus', 'jpko', 'zh'].includes(item.flag), `${id}/${item.code}: ${item.flag}`);
    }
  }
});

test('the set-filter chip text drops only the words "print"', () => {
  assert.equal(printChipLabel(printOptionMeta('yugioh', 'western')), 'TCG');
  assert.equal(printChipLabel(printOptionMeta('yugioh', 'japanese')), 'OCG');
  assert.equal(printChipLabel(printOptionMeta('one_piece', 'western')), 'English');
  assert.equal(printChipLabel(printOptionMeta('weiss_schwarz', 'japanese')), 'Japanese');
  assert.equal(printChipLabel(printOptionMeta('riftbound', 'all')), 'All');
});

test('Yu-Gi-Oh! files its editions as regions', () => {
  assert.equal(gamePrintConfig('yugioh').badgeLabel, 'Region');
  assert.equal(gamePrintConfig('pokemon').badgeLabel, 'Print');
  assert.equal(gamePrintConfig('one_piece').badgeLabel, 'Print');
});

test('an unknown or foreign code answers the game\'s own All prints', () => {
  assert.deepEqual(printOptionMeta('yugioh', 'chinese'), printOptionMeta('yugioh', 'all'));
  assert.deepEqual(printOptionMeta('magic', 'western'), { code: 'all', label: 'All prints' });
  assert.deepEqual(printOptionMeta('pokemon', ''), printOptionsForGame('pokemon')[0]);
});

test('a print-edition code names one listing language', () => {
  assert.equal(printLangToListingCode('western'), 'EN');
  assert.equal(printLangToListingCode('japanese'), 'JP');
  assert.equal(printLangToListingCode('chinese'), 'ZH');
  assert.equal(printLangToListingCode('all'), '');
  assert.equal(printLangToListingCode(''), '');
  assert.equal(printLangToListingCode(undefined), '');
  assert.equal(printLangToListingCode('korean'), '');
});

test('a row is classified by the game it belongs to', () => {
  assert.equal(inferSatellitePrintBucket({ name: '艾西丝 天海' }, 'weiss_schwarz'), 'japanese');
  assert.equal(inferSatellitePrintBucket({ name: 'Albedo Deck' }, 'weiss_schwarz'), 'western');
  assert.equal(inferSatellitePrintBucket({ name: 'Albedo', nationality: 'JP' }, 'weiss_schwarz'), 'japanese');
  assert.equal(inferSatellitePrintBucket({ name: 'Albedo', nationality: 'us' }, 'weiss_schwarz'), 'western');

  assert.equal(inferSatellitePrintBucket({ set: 'Rise of the Dragon White [OCG]' }, 'yugioh'), 'japanese');
  assert.equal(inferSatellitePrintBucket({ set: 'Age of Discovery' }, 'yugioh'), 'western');
  assert.equal(inferSatellitePrintBucket({ set: 'Legend of Startur' }, 'yugioh'), 'western');
  // An explicit nationality outranks what a title hints at.
  assert.equal(inferSatellitePrintBucket({ set: 'Something [OCG]', nationality: 'western' }, 'yugioh'), 'western');

  assert.equal(inferSatellitePrintBucket({ set: 'OP-01 ROMANCE DAWN' }, 'one_piece'), 'western');
  assert.equal(inferSatellitePrintBucket({ set: 'OP-05 ASIAN PROMOS' }, 'one_piece'), 'japanese');
  assert.equal(inferSatellitePrintBucket({ set: 'Primus Line Japanese Box' }, 'one_piece'), 'japanese');
  assert.equal(inferSatellitePrintBucket({ set: 'Chinese Exclusives' }, 'one_piece'), 'chinese');
  assert.equal(inferSatellitePrintBucket({ set: 'GB-01 CN Promo' }, 'one_piece'), 'chinese');

  // Riftbound names nothing on a set title: only the per-card table answers.
  assert.equal(inferSatellitePrintBucket({ id: 806602, set: 'Promos' }, 'riftbound'), 'korean');
  assert.equal(inferSatellitePrintBucket({ id: 999999, set: 'Promos' }, 'riftbound'), 'unknown');

  // A game with no chip never claims an edition.
  assert.equal(inferSatellitePrintBucket({ name: '黑魔术师', set: 'OCG' }, 'magic'), 'unknown');
  assert.equal(inferSatellitePrintBucket({}, 'pokemon'), 'unknown');
});

test('an unmarked Weiss Schwarz set stays under both edition chips', () => {
  const mixed = { name: 'Fate/stay night', nationality: '' };
  assert.equal(matchesGamePrint(mixed, 'all', 'weiss_schwarz'), true);
  assert.equal(matchesGamePrint(mixed, 'western', 'weiss_schwarz'), true);
  assert.equal(matchesGamePrint(mixed, 'japanese', 'weiss_schwarz'), true);
  // A set the catalogue does mark belongs to its own chip only.
  assert.equal(matchesGamePrint({ ...mixed, nationality: 'JP' }, 'western', 'weiss_schwarz'), false);
  assert.equal(matchesGamePrint({ ...mixed, nationality: 'us' }, 'japanese', 'weiss_schwarz'), false);
  // Korean decks are the Japanese print, not a third chip.
  assert.equal(matchesGamePrint({ name: '알베도', nationality: 'KO' }, 'japanese', 'weiss_schwarz'), true);
});

test('a marked Yu-Gi-Oh! or One Piece set leaves the other chip', () => {
  assert.equal(matchesGamePrint({ name: 'Age of Discovery' }, 'western', 'yugioh'), true);
  assert.equal(matchesGamePrint({ name: 'Age of Discovery' }, 'japanese', 'yugioh'), false);
  assert.equal(matchesGamePrint({ name: 'Legend of Blue-Eyes [OCG]' }, 'japanese', 'yugioh'), true);
  // A listing-mode game answers its own chip: the client keeps every row.
  assert.equal(matchesGamePrint({ name: 'Promos' }, 'chinese', 'riftbound'), true);
  assert.equal(matchesGamePrint({ name: 'Anything' }, 'japanese', 'magic'), true);
});

test('One Piece ships one worldwide blueprint and two region-locked ones', () => {
  // OP-01..OP-11, EB and ST are EN, JP and ZH off the same print run, and the
  // database files all of them `western`: only the regional sets narrow a chip.
  for (const want of ['western', 'japanese', 'chinese']) {
    assert.equal(matchesGamePrint({ set: 'OP-01 ROMANCE DAWN' }, want, 'one_piece'), true, `unmarked/${want}`);
    assert.equal(matchesGamePrint({ set: 'OP-01 ROMANCE DAWN', nationality: 'western' }, want, 'one_piece'), true, `western/${want}`);
    assert.equal(matchesGamePrint({ set: 'ST-13 SHANKS', nationality: 'us' }, want, 'one_piece'), true, `us/${want}`);
  }
  // The region-locked sets really are one region.
  assert.equal(matchesGamePrint({ set: 'OP-05 ASIAN PROMOS' }, 'japanese', 'one_piece'), true);
  assert.equal(matchesGamePrint({ set: 'OP-05 ASIAN PROMOS' }, 'western', 'one_piece'), false);
  assert.equal(matchesGamePrint({ set: 'OP-05 ASIAN PROMOS' }, 'chinese', 'one_piece'), false);
  assert.equal(matchesGamePrint({ set: 'Chinese Exclusives' }, 'chinese', 'one_piece'), true);
  assert.equal(matchesGamePrint({ set: 'Chinese Exclusives' }, 'western', 'one_piece'), false);
  assert.equal(matchesGamePrint({ set: 'Chinese Exclusives' }, 'japanese', 'one_piece'), false);
  // A row that states an Asian nationality of its own is not a worldwide copy.
  assert.equal(matchesGamePrint({ set: 'OP-01 ROMANCE DAWN', nationality: 'japanese' }, 'japanese', 'one_piece'), true);
  assert.equal(matchesGamePrint({ set: 'OP-01 ROMANCE DAWN', nationality: 'japanese' }, 'western', 'one_piece'), false);
  // Only One Piece is a hybrid catalogue: Yu-Gi-Oh! still excludes the other region.
  assert.equal(matchesGamePrint({ set: 'Age of Discovery', nationality: 'western' }, 'japanese', 'yugioh'), false);
});

test('a satellite row badges in its game\'s own short words', () => {
  assert.deepEqual(printBadgeForGame({ set: 'Dark Wing Blaster [OCG]' }, 'yugioh'), { text: 'OCG', bucket: 'japanese' });
  assert.equal(printBadgeForGame({ set: 'Age of Discovery' }, 'yugioh'), null);
  assert.deepEqual(printBadgeForGame({ name: '黒髪の大事業' }, 'weiss_schwarz'), { text: 'JP', bucket: 'japanese' });
  assert.deepEqual(printBadgeForGame({ set: 'OP-05 ASIAN PROMOS' }, 'one_piece'), { text: 'JP', bucket: 'japanese' });
  assert.deepEqual(printBadgeForGame({ set: 'Chinese Exclusives' }, 'one_piece'), { text: 'ZH', bucket: 'chinese' });
  // A row that states a printed language badges even when its set title says nothing.
  assert.deepEqual(printBadgeForGame({ id: 806602, set: 'Promos' }, 'riftbound'), { text: 'KO', bucket: 'korean' });
  assert.deepEqual(printBadgeForGame({ set: 'Set 4', printLanguage: 'ZH' }, 'riftbound'), { text: 'ZH', bucket: 'chinese' });
  assert.equal(printBadgeForGame({ set: 'Promos' }, 'riftbound'), null);
  assert.equal(printBadgeForGame({ name: '艾西丝' }, 'magic'), null);
});

test('the chip hands the card desk its listing language', () => {
  // An Asian printing of a game that sells it in several languages opens on the
  // chip's own; a language it is never sold in cannot open it.
  assert.equal(defaultTrendLanguage({ game: 'weiss_schwarz', nationality: 'korean', preferredLang: 'ID' }), 'ID');
  assert.equal(defaultTrendLanguage({ game: 'weiss_schwarz', nationality: 'korean', preferredLang: 'ZH' }), 'JP');
  assert.equal(defaultTrendLanguage({ game: 'weiss_schwarz', nationality: 'korean' }), 'JP');
  // A printing that states its own language keeps it over the chip.
  assert.equal(defaultTrendLanguage({ game: 'riftbound', printLanguage: 'KO', preferredLang: 'EN' }), 'KO');
  // A Japanese printing is Japanese whatever the western chip says.
  assert.equal(defaultTrendLanguage({ game: 'pokemon', nationality: 'japanese', preferredLang: 'EN' }), 'JP');
});

test('Pokémon options, labels and storage key are unchanged', async () => {
  const { locale, restore } = await localeWith();
  try {
    assert.deepEqual(locale.PRINT_LANGS, [
      { code: 'all', label: 'All prints' },
      { code: 'western', label: 'Western print', flag: 'euus', tag: 'EN' },
      { code: 'japanese', label: 'Japanese print', flag: 'jpko', tag: 'JP' },
      { code: 'chinese', label: 'Chinese print', flag: 'zh', tag: 'ZH' },
    ]);
    assert.deepEqual(locale.PRINT_LANGS, printOptionsForGame('pokemon'));
    assert.equal(locale.printLangMeta('japanese').flag, 'jpko');
    assert.equal(locale.printLangMeta('indonesian').code, 'all');
    assert.equal(gamePrintConfig('pokemon').storageKey, PRINT_STORAGE_KEY);
  } finally {
    restore();
  }
});

test('the stored chip is read per game, on the legacy key for Pokémon', async () => {
  const { locale, values, restore } = await localeWith({
    [PRINT_STORAGE_KEY]: 'japanese',
    [`${PRINT_STORAGE_KEY}.yugioh`]: 'western',
  });
  try {
    assert.equal(locale.getPrintLang('pokemon'), 'japanese');
    assert.equal(locale.getPrintLang('yugioh'), 'western');
    // No key for this game: its own first option, not another game's choice.
    assert.equal(locale.getPrintLang('one_piece'), 'all');
    // A game with no chip has no print to remember.
    assert.equal(locale.getPrintLang('magic'), 'all');
    // No argument is the game being browsed, which Node reads as Pokémon.
    assert.equal(locale.getPrintLang(), 'japanese');
    assert.equal(locale.setPrintLang('chinese', 'yugioh'), 'western', 'TCG/OCG only');
    assert.equal(values.get(`${PRINT_STORAGE_KEY}.yugioh`), 'western', 'not rewritten');
    assert.equal(locale.setPrintLang('japanese', 'one_piece'), 'japanese');
    assert.equal(values.get(`${PRINT_STORAGE_KEY}.one_piece`), 'japanese');
    assert.equal(locale.getPrintLang('pokemon'), 'japanese', 'one game does not move another');
    assert.equal(values.get(PRINT_STORAGE_KEY), 'japanese', 'Pokémon key untouched');
    assert.equal(locale.setPrintLang('western', 'magic'), 'all', 'nothing to store');
    assert.equal(values.has(`${PRINT_STORAGE_KEY}.magic`), false);
  } finally {
    restore();
  }
});

test('a stored korean chip is the Japanese print', async () => {
  const { locale, values, restore } = await localeWith({ [PRINT_STORAGE_KEY]: 'korean' });
  try {
    assert.equal(locale.getPrintLang('pokemon'), 'japanese');
    assert.equal(values.get(PRINT_STORAGE_KEY), 'korean', 'read-only normalisation');
  } finally {
    restore();
  }
});

test('writing a chip stores it, answers it and notifies', async () => {
  const { locale, values, restore } = await localeWith();
  try {
    let ticks = 0;
    const stop = locale.subscribePrintLang(() => { ticks += 1; });
    assert.equal(locale.getPrintLang('weiss_schwarz'), 'all');
    assert.equal(locale.setPrintLang('japanese', 'weiss_schwarz'), 'japanese');
    assert.equal(values.get(`${PRINT_STORAGE_KEY}.weiss_schwarz`), 'japanese');
    assert.equal(locale.getPrintLang('weiss_schwarz'), 'japanese');
    assert.equal(ticks, 1);
    // The same chip again is not a change: no write, no listener, no refetch.
    assert.equal(locale.setPrintLang('japanese', 'weiss_schwarz'), 'japanese');
    assert.equal(ticks, 1);
    assert.deepEqual(locale.printLangMeta('western', 'weiss_schwarz').label, 'English print');
    stop();
    locale.setPrintLang('all', 'weiss_schwarz');
    assert.equal(ticks, 1, 'unsubscribed');
  } finally {
    restore();
  }
});
