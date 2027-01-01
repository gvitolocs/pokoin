import { test } from 'node:test';
import assert from 'node:assert/strict';
import { buildDeckIndex } from './deck-index.js';
import { formatDeckText, parseDeckText, textStyles } from './deck-text.js';

function indexFromCards(game, cards) {
  return buildDeckIndex({
    game,
    version: 't',
    fields: ['key', 'name', 'kind', 'cost', 'colors', 'stats', 'cardId', 'number', 'set', 'image', 'printings'],
    cards: cards.map((c) => [
      c.key,
      c.name,
      c.kind || 'unit',
      c.cost ?? 1,
      c.colors || [],
      c.stats || {},
      c.cardId || c.key,
      c.number || c.key,
      c.set || '',
      '',
      [],
    ]),
  });
}

function canonicalItems(items) {
  return items
    .map((i) => `${i.section}::${i.key}::${i.qty}`)
    .sort();
}

test('round-trip for every game and style listed in RULES.md', () => {
  const fixtures = [
    {
      game: 'pokemon',
      cards: [
        { key: 'SSP-32', name: 'Charcadet', kind: 'pokemon', number: '32', set: 'SSP', stats: { setCode: 'SSP' } },
        { key: 'SSP-99', name: 'Nest Ball', kind: 'trainer', number: '99', set: 'SSP', stats: { setCode: 'SSP' } },
        { key: 'ENG-F', name: 'Basic Fire Energy', kind: 'energy', number: '2', set: 'SVE', stats: { setCode: 'SVE', basic: true } },
      ],
      items: [
        { key: 'SSP-32', name: 'Charcadet', number: '32', set: 'SSP', section: 'main', qty: 3 },
        { key: 'SSP-99', name: 'Nest Ball', number: '99', set: 'SSP', section: 'main', qty: 4 },
        { key: 'ENG-F', name: 'Basic Fire Energy', number: '2', set: 'SVE', section: 'main', qty: 6 },
      ],
    },
    {
      game: 'magic',
      cards: [
        { key: 'BOLT', name: 'Lightning Bolt', kind: 'instant', number: '101' },
        { key: 'NEG', name: 'Negate', kind: 'instant', number: '102' },
      ],
      items: [
        { key: 'BOLT', name: 'Lightning Bolt', number: '101', section: 'main', qty: 4 },
        { key: 'NEG', name: 'Negate', number: '102', section: 'side', qty: 2 },
      ],
    },
    {
      game: 'one_piece',
      cards: [
        { key: 'OP01-001', name: 'Roronoa Zoro', kind: 'leader', number: 'OP01-001' },
        { key: 'OP01-016', name: 'Nami', kind: 'character', number: 'OP01-016' },
      ],
      items: [
        { key: 'OP01-001', name: 'Roronoa Zoro', number: 'OP01-001', section: 'leader', qty: 1 },
        { key: 'OP01-016', name: 'Nami', number: 'OP01-016', section: 'main', qty: 4 },
      ],
    },
    {
      game: 'dragon_ball_super',
      cards: [
        { key: 'FB01-001', name: 'Son Goku', kind: 'leader', number: 'FB01-001' },
        { key: 'FB01-010', name: 'Vegeta', kind: 'battle', number: 'FB01-010' },
      ],
      items: [
        { key: 'FB01-001', name: 'Son Goku', number: 'FB01-001', section: 'leader', qty: 1 },
        { key: 'FB01-010', name: 'Vegeta', number: 'FB01-010', section: 'main', qty: 4 },
      ],
    },
    {
      game: 'digimon',
      cards: [
        { key: 'EX9-013', name: 'BlitzGreymon', kind: 'digimon', number: 'EX9-013' },
        { key: 'BT1-001', name: 'Koromon', kind: 'digi-egg', number: 'BT1-001' },
      ],
      items: [
        { key: 'BT1-001', name: 'Koromon', number: 'BT1-001', section: 'eggs', qty: 4 },
        { key: 'EX9-013', name: 'BlitzGreymon', number: 'EX9-013', section: 'main', qty: 4 },
      ],
    },
    {
      game: 'lorcana',
      cards: [
        { key: 'LOR-1', name: 'Aladdin - Street Rat', kind: 'character', number: '104' },
      ],
      items: [
        { key: 'LOR-1', name: 'Aladdin - Street Rat', number: '104', section: 'main', qty: 4 },
      ],
    },
    {
      game: 'star_wars',
      cards: [
        { key: 'SHD_013', name: 'Han Solo - Audacious Smuggler', kind: 'leader', number: 'SHD_013' },
        { key: 'SOR_025', name: 'Energy Conversion Lab', kind: 'base', number: 'SOR_025' },
        { key: 'SOR_140', name: 'R2-D2 - Ignoring Protocol', kind: 'unit', number: 'SOR_140' },
      ],
      items: [
        { key: 'SHD_013', name: 'Han Solo - Audacious Smuggler', number: 'SHD_013', section: 'leader', qty: 1 },
        { key: 'SOR_025', name: 'Energy Conversion Lab', number: 'SOR_025', section: 'base', qty: 1 },
        { key: 'SOR_140', name: 'R2-D2 - Ignoring Protocol', number: 'SOR_140', section: 'main', qty: 3 },
      ],
    },
    {
      game: 'riftbound',
      cards: [
        { key: 'RB-L1', name: 'Yasuo', kind: 'legend', number: 'RB-001' },
        { key: 'RB-S1', name: 'Seal of Unity', kind: 'spell', number: 'RB-010' },
      ],
      items: [
        { key: 'RB-L1', name: 'Yasuo', number: 'RB-001', section: 'legend', qty: 1 },
        { key: 'RB-S1', name: 'Seal of Unity', number: 'RB-010', section: 'main', qty: 3 },
      ],
    },
    {
      game: 'flesh_and_blood',
      cards: [
        { key: 'FAB-H', name: 'Dash', kind: 'hero', number: 'ARC001' },
        { key: 'IGN-1', name: 'Ignite', kind: 'action', number: 'MON001', stats: { pitch: 1 } },
        { key: 'IGN-3', name: 'Ignite', kind: 'action', number: 'MON003', stats: { pitch: 3 } },
      ],
      items: [
        { key: 'FAB-H', name: 'Dash', number: 'ARC001', section: 'hero', qty: 1 },
        { key: 'IGN-1', name: 'Ignite', number: 'MON001', section: 'main', qty: 3 },
        { key: 'IGN-3', name: 'Ignite', number: 'MON003', section: 'main', qty: 2 },
      ],
    },
    {
      game: 'gundam',
      cards: [
        { key: 'ST04-008', name: 'Strike Gundam', kind: 'unit', number: 'ST04-008' },
        { key: 'R-001', name: 'Resource Card', kind: 'resource', number: 'R-001' },
      ],
      items: [
        { key: 'ST04-008', name: 'Strike Gundam', number: 'ST04-008', section: 'main', qty: 4 },
        { key: 'R-001', name: 'Resource Card', number: 'R-001', section: 'resource', qty: 10 },
      ],
    },
    {
      game: 'yugioh',
      cards: [
        { key: 'BEWD', name: 'Blue-Eyes White Dragon', kind: 'monster', number: 'LOB-001', stats: { passcode: '89631139' } },
        { key: 'BEUD', name: 'Blue-Eyes Ultimate Dragon', kind: 'fusion', number: 'JMP-005', stats: { passcode: '23995346' } },
      ],
      items: [
        { key: 'BEWD', name: 'Blue-Eyes White Dragon', number: 'LOB-001', section: 'main', qty: 3 },
        { key: 'BEUD', name: 'Blue-Eyes Ultimate Dragon', number: 'JMP-005', section: 'extra', qty: 1 },
      ],
    },
    {
      game: 'final_fantasy',
      cards: [
        { key: '1-001H', name: 'Cloud', kind: 'forward', number: '1-001H' },
      ],
      items: [
        { key: '1-001H', name: 'Cloud', number: '1-001H', section: 'main', qty: 3 },
      ],
    },
  ];

  for (const fx of fixtures) {
    const idx = indexFromCards(fx.game, fx.cards);
    const deck = { game: fx.game, name: 'Test Deck', items: fx.items };
    for (const style of textStyles(fx.game)) {
      const text = formatDeckText(fx.game, deck, style.id, idx);
      const parsed = parseDeckText(fx.game, text, idx);
      assert.deepEqual(parsed.unknown, [], `Unexpected unknown lines for ${fx.game}/${style.id}: ${JSON.stringify(parsed.unknown)}`);
      assert.deepEqual(
        canonicalItems(parsed.items),
        canonicalItems(fx.items),
        `Round-trip mismatch for ${fx.game}/${style.id}\nText:\n${text}`,
      );
    }
  }
});

test('unknown lines include up to 3 guesses and YDK reports unknown passcodes', () => {
  const idx = indexFromCards('magic', [
    { key: '1', name: 'Lightning Bolt', number: '1' },
    { key: '2', name: 'Lightning Helix', number: '2' },
    { key: '3', name: 'Lightning Strike', number: '3' },
    { key: '4', name: 'Lightning Greaves', number: '4' },
  ]);
  const parsed = parseDeckText('magic', 'Deck\n4 Lightning Boltz\nSIDEBOARD:\n2 TotallyMissingCard', idx);
  assert.equal(parsed.unknown.length, 2);
  assert.ok(parsed.unknown[0].guesses.length >= 1 && parsed.unknown[0].guesses.length <= 3);
  assert.equal(parsed.unknown[0].line, 2);

  const ygoIdx = indexFromCards('yugioh', [
    { key: '89631139', name: 'Blue-Eyes White Dragon', number: 'LOB-001', stats: { passcode: '89631139' } },
  ]);
  const ydk = parseDeckText('yugioh', '#main\n89631139\n99999999\n#extra\n!side\n89631139', ygoIdx);
  assert.equal(ydk.style, 'ydk');
  assert.equal(ydk.unknown.length, 1);
  assert.equal(ydk.unknown[0].text, '99999999');
  assert.equal(ydk.items.length, 2);
});
