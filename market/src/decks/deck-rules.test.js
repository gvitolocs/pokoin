import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  DECK_RULES,
  checkDeck,
  getFormatRules,
  nextStep,
  sectionFor,
} from './deck-rules.js';

function makeCard(key, overrides = {}) {
  return {
    key,
    cardId: overrides.cardId || key,
    name: overrides.name || key,
    kind: overrides.kind || 'unit',
    cost: overrides.cost ?? 1,
    colors: overrides.colors || [],
    stats: overrides.stats || {},
    number: overrides.number || key,
    set: overrides.set || 'SET',
  };
}

function makeIndex(cards) {
  const byKey = new Map();
  const byCardId = new Map();
  for (const c of cards) {
    byKey.set(c.key, c);
    byCardId.set(String(c.cardId), c);
  }
  return { cards, byKey, byCardId };
}

function fillDistinct(prefix, count, opts = {}) {
  const cards = [];
  const items = [];
  const maxPer = opts.maxPer || 1;
  let remaining = count;
  let i = 1;
  while (remaining > 0) {
    const qty = Math.min(maxPer, remaining);
    const key = `${prefix}-${String(i).padStart(3, '0')}`;
    const card = makeCard(key, {
      name: `${prefix} Card ${i}`,
      number: key,
      ...(typeof opts.card === 'function' ? opts.card(i) : opts.card),
    });
    cards.push(card);
    items.push({
      key: card.key,
      cardId: card.cardId,
      name: card.name,
      number: card.number,
      set: card.set,
      section: opts.section || 'main',
      qty,
    });
    remaining -= qty;
    i += 1;
  }
  return { cards, items };
}

function errors(issues) {
  return issues.filter((i) => i.level === 'error');
}

function hasCode(issues, code, level) {
  return issues.some((i) => i.code === code && (!level || i.level === level));
}

// ---------------------------------------------------------------------------
// 1. Legal deck with zero errors for every game in the table
// ---------------------------------------------------------------------------

test('pokemon: legal standard & expanded deck has no errors', () => {
  const p = fillDistinct('PK', 20, { maxPer: 4, card: { kind: 'pokemon', stats: { stage: 'Basic' } } });
  const t = fillDistinct('TR', 28, { maxPer: 4, card: { kind: 'trainer' } });
  const energy = makeCard('ENG-W', { name: 'Basic Water Energy', kind: 'energy', stats: { basic: true } });
  const items = [...p.items, ...t.items, { key: energy.key, name: energy.name, section: 'main', qty: 12 }];
  const idx = makeIndex([...p.cards, ...t.cards, energy]);
  for (const format of ['standard', 'expanded']) {
    const deck = { game: 'pokemon', format, items };
    assert.deepEqual(errors(checkDeck(deck, idx)), []);
    assert.equal(nextStep(deck, idx), 'Ready');
  }
});

test('pokemon: rules for copy limit, ACE SPEC, Radiant note, basic pokemon, and basic energy', () => {
  const base = fillDistinct('PK', 55, { maxPer: 4, card: { kind: 'pokemon', stats: { stage: 'Basic' } } });
  const ace1 = makeCard('ACE-1', { name: 'Prime Catcher', kind: 'trainer', stats: { aceSpec: true } });
  const ace2 = makeCard('ACE-2', { name: 'Hero Cape', kind: 'trainer', stats: { aceSpec: true } });
  const rad1 = makeCard('RAD-1', { name: 'Radiant Greninja', kind: 'pokemon', stats: { stage: 'Basic', radiant: true } });
  const rad2 = makeCard('RAD-2', { name: 'Radiant Charizard', kind: 'pokemon', stats: { stage: 'Basic', radiant: true } });
  const dup = makeCard('DUP-1', { name: 'Pikachu', kind: 'pokemon', stats: { stage: 'Basic' } });
  const stage1 = makeCard('ST1-1', { name: 'Raichu', kind: 'pokemon', stats: { stage: 'Stage 1' } });
  const idx = makeIndex([...base.cards, ace1, ace2, rad1, rad2, dup, stage1]);

  const overCopy = { game: 'pokemon', format: 'standard', items: [...base.items, { key: dup.key, name: dup.name, section: 'main', qty: 5 }] };
  assert.ok(hasCode(checkDeck(overCopy, idx), 'copy_limit', 'error'));

  const twoAce = {
    game: 'pokemon',
    format: 'standard',
    items: [...base.items, { key: ace1.key, section: 'main', qty: 1 }, { key: ace2.key, section: 'main', qty: 1 }, { key: dup.key, section: 'main', qty: 3 }],
  };
  assert.ok(hasCode(checkDeck(twoAce, idx), 'ace_spec_limit', 'error'));

  const twoRad = {
    game: 'pokemon',
    format: 'standard',
    items: [...base.items, { key: rad1.key, section: 'main', qty: 1 }, { key: rad2.key, section: 'main', qty: 1 }, { key: dup.key, section: 'main', qty: 3 }],
  };
  assert.ok(hasCode(checkDeck(twoRad, idx), 'radiant_limit', 'note'));
  assert.equal(hasCode(checkDeck(twoRad, idx), 'radiant_limit', 'error'), false);

  const noBasic = { game: 'pokemon', format: 'standard', items: [{ key: stage1.key, section: 'main', qty: 4 }] };
  assert.ok(hasCode(checkDeck(noBasic, idx), 'missing_basic', 'error'));

  const wrongSize = { game: 'pokemon', format: 'standard', items: base.items.slice(0, 10) };
  assert.ok(hasCode(checkDeck(wrongSize, idx), 'section_min_main', 'error'));
  assert.match(nextStep(wrongSize, idx), /to go$/);
});

test('one_piece: legal deck and leader colour / copy / any-number / size rules', () => {
  const leader = makeCard('OP01-001', { name: 'Luffy', kind: 'leader', colors: ['Red'] });
  const main = fillDistinct('OP01', 50, { maxPer: 4, card: { kind: 'character', colors: ['Red'] } });
  const off = makeCard('OP01-999', { name: 'Kaido', kind: 'character', colors: ['Purple'] });
  const swarm = makeCard('OP02-100', { name: 'Pacifista', kind: 'character', colors: ['Red'], stats: { text: 'You may include any number of copies of this card in your deck.' } });
  const idx = makeIndex([leader, ...main.cards, off, swarm]);

  const legal = { game: 'one_piece', format: 'standard', items: [{ key: leader.key, section: 'leader', qty: 1 }, ...main.items] };
  assert.deepEqual(errors(checkDeck(legal, idx)), []);
  assert.equal(nextStep(legal, idx), 'Ready');

  const noLeader = { game: 'one_piece', format: 'standard', items: main.items };
  assert.equal(nextStep(noLeader, idx), 'Pick a leader');
  assert.ok(hasCode(checkDeck(noLeader, idx), 'section_min_leader', 'error'));

  const offColor = {
    game: 'one_piece',
    format: 'standard',
    items: [{ key: leader.key, section: 'leader', qty: 1 }, ...main.items.slice(0, -1), { key: off.key, name: off.name, section: 'main', qty: 2 }],
  };
  assert.ok(hasCode(checkDeck(offColor, idx), 'off_colour', 'error'));

  const anyNum = {
    game: 'one_piece',
    format: 'standard',
    items: [{ key: leader.key, section: 'leader', qty: 1 }, { key: swarm.key, section: 'main', qty: 50 }],
  };
  assert.deepEqual(errors(checkDeck(anyNum, idx)), []);

  const reprint = makeCard('OP01-002-ALT', { name: 'Nami', number: 'OP01-002', kind: 'character', colors: ['Red'] });
  const orig = makeCard('OP01-002', { name: 'Nami', number: 'OP01-002', kind: 'character', colors: ['Red'] });
  const idx2 = makeIndex([leader, reprint, orig]);
  const fiveByNum = {
    game: 'one_piece',
    format: 'standard',
    items: [{ key: leader.key, section: 'leader', qty: 1 }, { key: orig.key, section: 'main', qty: 3 }, { key: reprint.key, section: 'main', qty: 2 }],
  };
  assert.ok(hasCode(checkDeck(fiveByNum, idx2), 'copy_limit', 'error'));
});

test('riftbound: legal deck, unconfirmed sizes as notes, signature cap, unique battlefields, domain check', () => {
  const legend = makeCard('RB-L', { name: 'Yasuo', kind: 'legend', colors: ['Calm', 'Chaos'] });
  const champ = makeCard('RB-C', { name: 'Yasuo Champ', kind: 'champion', colors: ['Calm'] });
  const main = fillDistinct('RB-M', 39, { maxPer: 3, card: { kind: 'unit', colors: ['Calm'] } });
  const runes = fillDistinct('RB-R', 12, { maxPer: 12, section: 'runes', card: { kind: 'rune', colors: ['Chaos'] } });
  const bfs = fillDistinct('RB-B', 3, { maxPer: 1, section: 'battlefields', card: { kind: 'battlefield' } });
  const sig = makeCard('RB-SIG', { name: 'Last Breath', kind: 'spell', colors: ['Calm'], stats: { tags: ['signature'] } });
  const offDom = makeCard('RB-OFF', { name: 'Fireball', kind: 'spell', colors: ['Fury'] });
  const idx = makeIndex([legend, champ, ...main.cards, ...runes.cards, ...bfs.cards, sig, offDom]);

  const legal = {
    game: 'riftbound',
    format: 'standard',
    items: [
      { key: legend.key, section: 'legend', qty: 1 },
      { key: champ.key, section: 'champion', qty: 1 },
      ...main.items,
      ...runes.items,
      ...bfs.items,
    ],
  };
  assert.deepEqual(checkDeck(legal, idx), []);
  assert.equal(getFormatRules('riftbound', 'standard').confirmed, false);

  // Sizes on unconfirmed format show as note, not error.
  const shortMain = { ...legal, items: legal.items.slice(0, 5) };
  assert.ok(hasCode(checkDeck(shortMain, idx), 'section_min_main', 'note'));
  assert.equal(hasCode(checkDeck(shortMain, idx), 'section_min_main', 'error'), false);

  // Duplicate battlefield name fails as note.
  const dupBf = {
    ...legal,
    items: legal.items.filter((i) => i.section !== 'battlefields').concat([{ key: bfs.cards[0].key, name: bfs.cards[0].name, section: 'battlefields', qty: 3 }]),
  };
  assert.ok(hasCode(checkDeck(dupBf, idx), 'unique_names_battlefields', 'note'));

  // Signature cap (3 max) is an error.
  const sigOver = { ...legal, items: [...legal.items, { key: sig.key, section: 'main', qty: 4 }] };
  assert.ok(hasCode(checkDeck(sigOver, idx), 'signature_limit', 'error'));

  // Domain check outside legend.
  const badDomain = { ...legal, items: [...legal.items, { key: offDom.key, section: 'main', qty: 1 }] };
  assert.ok(hasCode(checkDeck(badDomain, idx), 'off_colour', 'error'));
});

test('magic: sixty & commander legal decks and rules', () => {
  const spells = fillDistinct('MTG', 36, { maxPer: 4, card: { kind: 'creature' } });
  const forest = makeCard('FOREST', { name: 'Forest', kind: 'land', stats: { basic: true } });
  const side = fillDistinct('SIDE', 15, { maxPer: 3, section: 'side', card: { kind: 'instant' } });
  const cmd = makeCard('CMD', { name: 'Atraxa', kind: 'creature' });
  const cmdMain = fillDistinct('CM', 99, { maxPer: 1, card: { kind: 'sorcery' } });
  const idx = makeIndex([...spells.cards, forest, ...side.cards, cmd, ...cmdMain.cards]);

  const sixty = {
    game: 'magic',
    format: 'sixty',
    items: [...spells.items, { key: forest.key, name: 'Forest', section: 'main', qty: 24 }, ...side.items],
  };
  assert.deepEqual(errors(checkDeck(sixty, idx)), []);

  const badSide = {
    game: 'magic',
    format: 'sixty',
    items: [...sixty.items, { key: 'EXTRA', name: 'Bolt', section: 'side', qty: 1 }],
  };
  assert.ok(hasCode(checkDeck(badSide, idx), 'section_max_side', 'error'));

  // 4 copies across main + side (3 main + 2 side = 5) fails.
  const cross = {
    game: 'magic',
    format: 'sixty',
    items: [
      ...sixty.items.filter((i) => i.key !== spells.cards[0].key),
      { key: spells.cards[0].key, section: 'main', qty: 3 },
      { key: spells.cards[0].key, section: 'side', qty: 2 },
    ],
  };
  assert.ok(hasCode(checkDeck(cross, idx), 'copy_limit', 'error'));

  const commander = {
    game: 'magic',
    format: 'commander',
    items: [{ key: cmd.key, section: 'commander', qty: 1 }, ...cmdMain.items],
  };
  assert.deepEqual(errors(checkDeck(commander, idx)), []);

  const dupCmd = {
    game: 'magic',
    format: 'commander',
    items: [{ key: cmd.key, section: 'commander', qty: 1 }, ...cmdMain.items.slice(0, -1), { key: cmdMain.cards[0].key, section: 'main', qty: 1 }],
  };
  assert.ok(hasCode(checkDeck(dupCmd, idx), 'copy_limit', 'error'));
});

test('yugioh: legal deck, extra deck routing, and copy limit across all three', () => {
  const main = fillDistinct('YGO-M', 40, { maxPer: 3, card: { kind: 'monster' } });
  const fusion = makeCard('YGO-F', { name: 'Blue-Eyes Ultimate', kind: 'fusion' });
  const side = makeCard('YGO-S', { name: 'Ash Blossom', kind: 'monster' });
  const idx = makeIndex([...main.cards, fusion, side]);

  assert.equal(sectionFor(fusion, getFormatRules('yugioh', 'advanced')), 'extra');
  assert.equal(sectionFor(makeCard('SYN', { kind: 'synchro' }), 'yugioh'), 'extra');
  assert.equal(sectionFor(makeCard('XYZ', { kind: 'xyz' }), 'yugioh'), 'extra');
  assert.equal(sectionFor(makeCard('LNK', { kind: 'link' }), 'yugioh'), 'extra');

  const legal = {
    game: 'yugioh',
    format: 'advanced',
    items: [...main.items, { key: fusion.key, section: 'extra', qty: 3 }, { key: side.key, section: 'side', qty: 3 }],
  };
  assert.deepEqual(errors(checkDeck(legal, idx)), []);

  const cross = {
    game: 'yugioh',
    format: 'advanced',
    items: [...main.items, { key: side.key, section: 'main', qty: 2 }, { key: side.key, section: 'side', qty: 2 }],
  };
  assert.ok(hasCode(checkDeck(cross, idx), 'copy_limit', 'error'));

  const extraOver = {
    game: 'yugioh',
    format: 'advanced',
    items: [...main.items, { key: fusion.key, section: 'extra', qty: 16 }],
  };
  assert.ok(hasCode(checkDeck(extraOver, idx), 'section_max_extra', 'error'));
});

test('lorcana: legal core & infinity deck and 2-ink rule', () => {
  const main = fillDistinct('LOR', 60, { maxPer: 4, card: { kind: 'character', colors: ['Amber', 'Steel'] } });
  const third = makeCard('LOR-3', { name: 'Ruby Card', kind: 'action', colors: ['Ruby'] });
  const idx = makeIndex([...main.cards, third]);

  for (const format of ['core', 'infinity']) {
    const legal = { game: 'lorcana', format, items: main.items };
    assert.deepEqual(errors(checkDeck(legal, idx)), []);
    const bad = { game: 'lorcana', format, items: [...main.items, { key: third.key, section: 'main', qty: 1 }] };
    assert.ok(hasCode(checkDeck(bad, idx), 'too_many_colors', 'error'));
  }
});

test('flesh_and_blood: classic & silver_age with name_pitch copies, class note, rarity note', () => {
  const hero = makeCard('FAB-H', { name: 'Dash', kind: 'hero', stats: { class: 'Mechanologist' } });
  const main = fillDistinct('FAB-M', 60, { maxPer: 3, card: { kind: 'action', stats: { class: 'Mechanologist', rarity: 'common', pitch: 1 } } });
  const red = makeCard('IGN-R', { name: 'Ignite', kind: 'action', stats: { class: 'Mechanologist', rarity: 'common', pitch: 1 } });
  const blue = makeCard('IGN-B', { name: 'Ignite', kind: 'action', stats: { class: 'Mechanologist', rarity: 'common', pitch: 3 } });
  const offClass = makeCard('FAB-OC', { name: 'Brute Swing', kind: 'action', stats: { class: 'Brute', rarity: 'common' } });
  const majestic = makeCard('FAB-MAJ', { name: 'Big Card', kind: 'action', stats: { class: 'Mechanologist', rarity: 'majestic' } });
  const idx = makeIndex([hero, ...main.cards, red, blue, offClass, majestic]);

  // 3 red + 3 blue is legal in Classic.
  const classic = {
    game: 'flesh_and_blood',
    format: 'classic',
    items: [
      { key: hero.key, section: 'hero', qty: 1 },
      ...main.items.slice(0, -2),
      { key: red.key, section: 'main', qty: 3 },
      { key: blue.key, section: 'main', qty: 3 },
    ],
  };
  assert.deepEqual(errors(checkDeck(classic, idx)), []);

  // Off-class is a note, never an error.
  const withOff = { ...classic, items: [...classic.items, { key: offClass.key, section: 'main', qty: 1 }] };
  assert.ok(hasCode(checkDeck(withOff, idx), 'off_class', 'note'));
  assert.equal(hasCode(checkDeck(withOff, idx), 'off_class', 'error'), false);

  // Silver Age caps at 2 by name_pitch and notes non-common/rare.
  const saMain = fillDistinct('SA', 40, { maxPer: 2, card: { kind: 'action', stats: { rarity: 'common' } } });
  const saIdx = makeIndex([hero, ...saMain.cards, red, majestic]);
  const sa = { game: 'flesh_and_blood', format: 'silver_age', items: [{ key: hero.key, section: 'hero', qty: 1 }, ...saMain.items] };
  assert.deepEqual(errors(checkDeck(sa, saIdx)), []);
  const saOver = { ...sa, items: [...sa.items, { key: red.key, section: 'main', qty: 3 }] };
  assert.ok(hasCode(checkDeck(saOver, saIdx), 'copy_limit', 'error'));
  const saMaj = { ...sa, items: [...sa.items, { key: majestic.key, section: 'main', qty: 1 }] };
  assert.ok(hasCode(checkDeck(saMaj, saIdx), 'rarity_restricted', 'note'));
});

test('digimon: legal deck, digi-egg routing, and eggs max 5', () => {
  const main = fillDistinct('BT1', 50, { maxPer: 4, card: { kind: 'digimon' } });
  const egg = makeCard('BT1-EGG', { name: 'Koromon', kind: 'digi-egg' });
  const idx = makeIndex([...main.cards, egg]);

  assert.equal(sectionFor(egg, 'digimon'), 'eggs');
  const legal = { game: 'digimon', format: 'standard', items: [...main.items, { key: egg.key, section: 'eggs', qty: 4 }] };
  assert.deepEqual(errors(checkDeck(legal, idx)), []);

  const tooManyEggs = { game: 'digimon', format: 'standard', items: [...main.items, { key: egg.key, section: 'eggs', qty: 6 }] };
  assert.ok(hasCode(checkDeck(tooManyEggs, idx), 'section_max_eggs', 'error'));
});

test('dragon_ball_super: fusion_world & masters group caps and colour check', () => {
  const leader = makeCard('FB01-L', { name: 'Goku', kind: 'leader', colors: ['Red'] });
  const main = fillDistinct('FB01', 50, { maxPer: 4, card: { kind: 'battle', colors: ['Red'] } });
  const sc = makeCard('SC-1', { name: 'Super Combo', kind: 'battle', colors: ['Red'], stats: { superCombo: true } });
  const sc2 = makeCard('SC-2', { name: 'Super Combo 2', kind: 'battle', colors: ['Red'], stats: { superCombo: true } });
  const ult = makeCard('ULT-1', { name: 'Ult 1', kind: 'battle', colors: ['Red'], stats: { ultimate: true } });
  const ult2 = makeCard('ULT-2', { name: 'Ult 2', kind: 'battle', colors: ['Red'], stats: { ultimate: true } });
  const db = makeCard('DB-1', { name: 'One-Star [Dragon Ball]', kind: 'extra', colors: ['Red'] });
  const z = fillDistinct('ZD', 5, { maxPer: 4, section: 'z', card: { kind: 'z-battle', colors: ['Red'] } });
  const idx = makeIndex([leader, ...main.cards, sc, sc2, ult, ult2, db, ...z.cards]);

  const fw = { game: 'dragon_ball_super', format: 'fusion_world', items: [{ key: leader.key, section: 'leader', qty: 1 }, ...main.items] };
  assert.deepEqual(errors(checkDeck(fw, idx)), []);
  const fwSc = { ...fw, items: [...fw.items, { key: sc.key, section: 'main', qty: 3 }, { key: sc2.key, section: 'main', qty: 2 }] };
  assert.ok(hasCode(checkDeck(fwSc, idx), 'super_combo_limit', 'error'));

  const masters = { game: 'dragon_ball_super', format: 'masters', items: [{ key: leader.key, section: 'leader', qty: 1 }, ...main.items, ...z.items] };
  assert.deepEqual(errors(checkDeck(masters, idx)), []);
  const mUlt = { ...masters, items: [...masters.items, { key: ult.key, section: 'main', qty: 1 }, { key: ult2.key, section: 'main', qty: 1 }] };
  assert.ok(hasCode(checkDeck(mUlt, idx), 'ultimate_limit', 'error'));
  const mDb = { ...masters, items: [...masters.items, { key: db.key, section: 'main', qty: 8 }] };
  assert.ok(hasCode(checkDeck(mDb, idx), 'dragon_ball_limit', 'error'));

  assert.equal(getFormatRules('dragon_ball_super', 'fusion_world').line, 'fusion_world');
  assert.equal(getFormatRules('dragon_ball_super', 'masters').line, 'masters');
  assert.equal(sectionFor(makeCard('ZU-1', { kind: 'z-unison' }), getFormatRules('dragon_ball_super', 'masters')), 'z');
});

test('number copy limit keys off card.key even when printed numbers carry endings', () => {
  const leader = makeCard('OP01-001', { name: 'Luffy', kind: 'leader', colors: ['Red'] });
  const a = makeCard('OP01-016', { name: 'Nami', number: 'OP01-016-SPR', kind: 'character', colors: ['Red'] });
  const b = makeCard('OP01-016', { name: 'Nami', number: 'OP01-016_p2', kind: 'character', colors: ['Red'] });
  const idx = makeIndex([leader, a, b]);
  const over = {
    game: 'one_piece',
    format: 'standard',
    items: [
      { key: leader.key, section: 'leader', qty: 1 },
      { key: a.key, number: a.number, section: 'main', qty: 3 },
      { key: b.key, number: b.number, section: 'main', qty: 2 },
    ],
  };
  assert.ok(hasCode(checkDeck(over, idx), 'copy_limit', 'error'));
});

test('star_wars: premier, eternal, twin_suns and off-aspect note', () => {
  const l1 = makeCard('SWU-L1', { name: 'Han Solo', kind: 'leader', colors: ['Cunning', 'Heroism'] });
  const l2 = makeCard('SWU-L2', { name: 'Luke', kind: 'leader', colors: ['Vigilance', 'Heroism'] });
  const base = makeCard('SWU-B', { name: 'Base', kind: 'base', colors: ['Command'] });
  const main50 = fillDistinct('SWU-M', 50, { maxPer: 3, card: { kind: 'unit', colors: ['Cunning'] } });
  const main80 = fillDistinct('SWU-T', 80, { maxPer: 1, card: { kind: 'unit', colors: ['Cunning'] } });
  const off = makeCard('SWU-OFF', { name: 'Vader', kind: 'unit', colors: ['Villainy'] });
  const idx = makeIndex([l1, l2, base, ...main50.cards, ...main80.cards, off]);

  for (const format of ['premier', 'eternal']) {
    const legal = {
      game: 'star_wars',
      format,
      items: [{ key: l1.key, section: 'leader', qty: 1 }, { key: base.key, section: 'base', qty: 1 }, ...main50.items],
    };
    assert.deepEqual(errors(checkDeck(legal, idx)), []);
    const withOff = { ...legal, items: [...legal.items, { key: off.key, section: 'main', qty: 1 }] };
    assert.ok(hasCode(checkDeck(withOff, idx), 'off_aspect', 'note'));
    assert.equal(hasCode(checkDeck(withOff, idx), 'off_aspect', 'error'), false);
  }

  const ts = {
    game: 'star_wars',
    format: 'twin_suns',
    items: [{ key: l1.key, section: 'leader', qty: 1 }, { key: l2.key, section: 'leader', qty: 1 }, { key: base.key, section: 'base', qty: 1 }, ...main80.items],
  };
  assert.deepEqual(errors(checkDeck(ts, idx)), []);
});

test('gundam: legal deck, unlimited resources, token ban, 2-colour max', () => {
  const main = fillDistinct('GD', 50, { maxPer: 4, card: { kind: 'unit', colors: ['Blue', 'White'] } });
  const res = makeCard('GD-RES', { name: 'Resource', kind: 'resource' });
  const token = makeCard('GD-EXB', { name: 'EX Base', kind: 'token' });
  const third = makeCard('GD-3', { name: 'Red MS', kind: 'unit', colors: ['Red'] });
  const idx = makeIndex([...main.cards, res, token, third]);

  const legal = { game: 'gundam', format: 'standard', items: [...main.items, { key: res.key, section: 'resource', qty: 10 }] };
  assert.deepEqual(errors(checkDeck(legal, idx)), []);
  assert.ok(hasCode(checkDeck({ ...legal, items: [...legal.items, { key: token.key, section: 'main', qty: 1 }] }, idx), 'token_not_allowed', 'error'));
  assert.ok(hasCode(checkDeck({ ...legal, items: [...legal.items, { key: third.key, section: 'main', qty: 1 }] }, idx), 'too_many_colors', 'error'));
});

test('union_arena: legal deck, trigger caps, and single title code', () => {
  const main = fillDistinct('UA', 50, { maxPer: 4, card: { kind: 'character', number: 'UA01/001' } });
  const ap = makeCard('UA-AP', { name: 'AP Card', kind: 'ap' });
  const sp = makeCard('UA-SP', { name: 'Special', kind: 'event', number: 'UA01/099', stats: { trigger: 'special' } });
  const otherTitle = makeCard('UA02-1', { name: 'Other', kind: 'character', number: 'UA02/001' });
  const idx = makeIndex([...main.cards.map((c, i) => ({ ...c, number: `UA01/${String(i + 1).padStart(3, '0')}` })), ap, sp, otherTitle]);

  const legal = { game: 'union_arena', format: 'standard', items: [...main.items, { key: ap.key, section: 'ap', qty: 3 }] };
  assert.deepEqual(errors(checkDeck(legal, idx)), []);
  assert.ok(hasCode(checkDeck({ ...legal, items: [...legal.items, { key: sp.key, section: 'main', qty: 5 }] }, idx), 'special_trigger_limit', 'error'));
  assert.ok(hasCode(checkDeck({ ...legal, items: [...legal.items, { key: otherTitle.key, section: 'main', qty: 1 }] }, idx), 'mixed_titles', 'error'));
});

test('vanguard: legal deck, trigger/heal/over/sentinel caps, nation note, unconfirmed size', () => {
  const ride = fillDistinct('VG-R', 4, { maxPer: 1, section: 'ride', card: { kind: 'unit', stats: { nation: 'Keter' } } });
  const main = fillDistinct('VG-M', 50, { maxPer: 4, card: { kind: 'unit', stats: { nation: 'Keter' } } });
  const over = makeCard('VG-OT', { name: 'Over', kind: 'trigger', stats: { nation: 'Keter', trigger: 'over' } });
  const other = makeCard('VG-N2', { name: 'Dark', kind: 'unit', stats: { nation: 'Dark States' } });
  const idx = makeIndex([...ride.cards, ...main.cards, over, other]);

  const legal = { game: 'vanguard', format: 'standard', items: [...ride.items, ...main.items] };
  assert.deepEqual(errors(checkDeck(legal, idx)), []);
  assert.ok(hasCode(checkDeck({ ...legal, items: [...legal.items, { key: over.key, section: 'main', qty: 2 }] }, idx), 'over_limit', 'error'));
  assert.ok(hasCode(checkDeck({ ...legal, items: [...legal.items, { key: other.key, section: 'main', qty: 1 }] }, idx), 'mixed_nations', 'note'));
});

test('battle_spirits_saga, weiss_schwarz, final_fantasy, shadowverse_evolve, grand_archive, sorcery, and unknown game', () => {
  // Battle Spirits Saga
  const bss = fillDistinct('BSS', 50, { maxPer: 4 });
  assert.deepEqual(errors(checkDeck({ game: 'battle_spirits_saga', format: 'standard', items: bss.items }, makeIndex(bss.cards))), []);

  // Weiss Schwarz
  const ws = fillDistinct('WS', 50, { maxPer: 4, card: { stats: { title: 'Frieren' } } });
  const cx = makeCard('WS-CX', { name: 'Climax', kind: 'climax', stats: { title: 'Frieren' } });
  const wsIdx = makeIndex([...ws.cards, cx]);
  assert.deepEqual(errors(checkDeck({ game: 'weiss_schwarz', format: 'standard', items: ws.items }, wsIdx)), []);
  assert.ok(hasCode(checkDeck({ game: 'weiss_schwarz', format: 'standard', items: [...ws.items, { key: cx.key, section: 'main', qty: 9 }] }, wsIdx), 'climax_limit', 'error'));

  // Final Fantasy
  const ff = fillDistinct('FF', 50, { maxPer: 3 });
  const lb = fillDistinct('FF-LB', 8, { maxPer: 3, section: 'lb', card: { kind: 'lb' } });
  const lbExtra = makeCard('FF-LBE', { name: 'LB Extra', kind: 'lb' });
  const ffIdx = makeIndex([...ff.cards, ...lb.cards, lbExtra]);
  assert.deepEqual(errors(checkDeck({ game: 'final_fantasy', format: 'standard', items: [...ff.items, ...lb.items] }, ffIdx)), []);
  assert.ok(hasCode(checkDeck({ game: 'final_fantasy', format: 'standard', items: [...ff.items, ...lb.items, { key: lbExtra.key, section: 'lb', qty: 1 }] }, ffIdx), 'section_max_lb', 'error'));

  // Shadowverse Evolve (3 per section + leader class or Neutral)
  const svLeader = makeCard('SV-L', { name: 'Arisa', kind: 'leader', stats: { class: 'Forestcraft' } });
  const svMain = fillDistinct('SV-M', 40, { maxPer: 3, card: { kind: 'follower', stats: { class: 'Neutral' } } });
  const svEv = makeCard('SV-E', { name: 'Shared Card', kind: 'evolve', stats: { class: 'Forestcraft' } });
  const svMainShared = makeCard('SV-MS', { name: 'Shared Card', kind: 'follower', stats: { class: 'Forestcraft' } });
  const svBad = makeCard('SV-B', { name: 'Runecraft Spell', kind: 'spell', stats: { class: 'Runecraft' } });
  const svIdx = makeIndex([svLeader, ...svMain.cards, svEv, svMainShared, svBad]);
  const svLegal = {
    game: 'shadowverse_evolve',
    format: 'standard',
    items: [
      { key: svLeader.key, section: 'leader', qty: 1 },
      ...svMain.items.slice(0, -1),
      { key: svMainShared.key, section: 'main', qty: 3 },
      { key: svEv.key, section: 'evolve', qty: 3 },
    ],
  };
  assert.deepEqual(errors(checkDeck(svLegal, svIdx)), []);
  assert.ok(hasCode(checkDeck({ ...svLegal, items: [...svLegal.items, { key: svBad.key, section: 'main', qty: 1 }] }, svIdx), 'off_class', 'error'));

  // Grand Archive (main 4, material 1)
  const gaMat = makeCard('GA-MAT', { name: 'Spirit of Fire', kind: 'material' });
  const gaMain = fillDistinct('GA-M', 60, { maxPer: 4 });
  const gaIdx = makeIndex([gaMat, ...gaMain.cards]);
  const gaLegal = { game: 'grand_archive', format: 'standard', items: [{ key: gaMat.key, section: 'material', qty: 1 }, ...gaMain.items] };
  assert.deepEqual(errors(checkDeck(gaLegal, gaIdx)), []);
  assert.ok(hasCode(checkDeck({ ...gaLegal, items: [{ key: gaMat.key, section: 'material', qty: 2 }, ...gaMain.items] }, gaIdx), 'copy_limit', 'error'));

  // Sorcery (rarity caps)
  const av = makeCard('SO-AV', { name: 'Avatar', kind: 'avatar' });
  const sp = fillDistinct('SO-S', 60, { maxPer: 4, section: 'spellbook', card: { kind: 'spell', stats: { rarity: 'Ordinary' } } });
  const at = fillDistinct('SO-A', 30, { maxPer: 4, section: 'atlas', card: { kind: 'site', stats: { rarity: 'Ordinary' } } });
  const uniq = makeCard('SO-U', { name: 'One Ring', kind: 'artifact', stats: { rarity: 'Unique' } });
  const soIdx = makeIndex([av, ...sp.cards, ...at.cards, uniq]);
  const soLegal = { game: 'sorcery', format: 'constructed', items: [{ key: av.key, section: 'avatar', qty: 1 }, ...sp.items, ...at.items] };
  assert.deepEqual(errors(checkDeck(soLegal, soIdx)), []);
  assert.ok(hasCode(checkDeck({ ...soLegal, items: [...soLegal.items, { key: uniq.key, section: 'spellbook', qty: 2 }] }, soIdx), 'copy_limit', 'error'));

  // Every other game
  const unk = checkDeck({ game: 'obscure_tcg', items: [{ key: 'X', qty: 10 }] });
  assert.equal(unk[0].level, 'note');
  assert.match(unk[0].text, /no rule check/i);
  assert.ok(Object.keys(DECK_RULES).length >= 18);
});

test('sectionFor routes a second Riftbound champion unit to main when champion slot is full', () => {
  const format = getFormatRules('riftbound', 'standard');
  const champ1 = makeCard('RB-C1', { name: 'Yasuo Champ', kind: 'champion', colors: ['Calm'] });
  const champ2 = makeCard('RB-C2', { name: 'Ahri Champ', kind: 'champion', colors: ['Calm'] });

  assert.equal(sectionFor(champ1, format, { items: [] }), 'champion');
  const filled = { items: [{ key: champ1.key, section: 'champion', qty: 1 }] };
  assert.equal(sectionFor(champ2, format, filled), 'main');
  assert.equal(sectionFor(champ1, format, filled), 'main');
});

test('Colorless, Colourless, and Neutral are never outside a leader or legend colours', () => {
  const opLeader = makeCard('OP-L', { name: 'Luffy', kind: 'leader', colors: ['Red'] });
  const opColorless = makeCard('OP-C', { name: 'Colorless Card', kind: 'character', colors: ['Colorless'] });
  const opColourless = makeCard('OP-CU', { name: 'Colourless Card', kind: 'character', colors: ['Colourless'] });
  const opNeutral = makeCard('OP-N', { name: 'Neutral Card', kind: 'character', colors: ['Neutral'] });
  const opIdx = makeIndex([opLeader, opColorless, opColourless, opNeutral]);
  const opDeck = {
    game: 'one_piece',
    format: 'standard',
    items: [
      { key: opLeader.key, section: 'leader', qty: 1 },
      { key: opColorless.key, section: 'main', qty: 1 },
      { key: opColourless.key, section: 'main', qty: 1 },
      { key: opNeutral.key, section: 'main', qty: 1 },
    ],
  };
  assert.equal(hasCode(checkDeck(opDeck, opIdx), 'off_colour'), false);

  const rbLegend = makeCard('RB-L', { name: 'Yasuo', kind: 'legend', colors: ['Calm'] });
  const rbNeutral = makeCard('RB-N', { name: 'Neutral Spell', kind: 'spell', colors: ['Neutral'] });
  const rbIdx = makeIndex([rbLegend, rbNeutral]);
  const rbDeck = {
    game: 'riftbound',
    format: 'standard',
    items: [
      { key: rbLegend.key, section: 'legend', qty: 1 },
      { key: rbNeutral.key, section: 'main', qty: 1 },
    ],
  };
  assert.equal(hasCode(checkDeck(rbDeck, rbIdx), 'off_colour'), false);

  const gdA = makeCard('GD-A', { name: 'Blue', kind: 'unit', colors: ['Blue'] });
  const gdB = makeCard('GD-B', { name: 'White', kind: 'unit', colors: ['White'] });
  const gdC = makeCard('GD-C', { name: 'Colorless', kind: 'unit', colors: ['Colorless'] });
  const gdIdx = makeIndex([gdA, gdB, gdC]);
  const gdDeck = {
    game: 'gundam',
    format: 'standard',
    items: [
      { key: gdA.key, section: 'main', qty: 1 },
      { key: gdB.key, section: 'main', qty: 1 },
      { key: gdC.key, section: 'main', qty: 1 },
    ],
  };
  assert.equal(hasCode(checkDeck(gdDeck, gdIdx), 'too_many_colors'), false);
});
