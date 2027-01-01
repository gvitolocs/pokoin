/** Dev-only deck preview (`?deckPreview=1`): fakes `/api/deck-cards` and `/api/marketplace-decks` with made-up cards. */

export const DECK_PREVIEW_BANNER = 'Deck preview — made-up data for local review.';

export function allowDeckPreview(search = '') {
  if (!import.meta.env?.DEV) return false;
  const raw = typeof search === 'string'
    ? search
    : (typeof window !== 'undefined' ? window.location.search : '');
  const params = new URLSearchParams(raw.startsWith('?') ? raw.slice(1) : raw);
  return params.get('deckPreview') === '1';
}

/** Generate an inline SVG card art data URI so preview works offline with zero network calls. */
function cardSvgDataUri(title, sub, colorA, colorB, badge) {
  const esc = (s) => String(s || '').replace(/[<>&'"]/g, (c) => ({ '<': '&lt;', '>': '&gt;', '&': '&amp;', "'": '&#39;', '"': '&quot;' }[c]));
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 252 352">
    <defs>
      <linearGradient id="g" x1="0" y1="0" x2="1" y2="1">
        <stop offset="0%" stop-color="${colorA}"/>
        <stop offset="100%" stop-color="${colorB}"/>
      </linearGradient>
    </defs>
    <rect width="252" height="352" rx="16" fill="#14121c"/>
    <rect x="8" y="8" width="236" height="336" rx="12" fill="url(#g)" stroke="#ffffff33" stroke-width="2"/>
    <rect x="18" y="54" width="216" height="172" rx="8" fill="#00000040" stroke="#ffffff22"/>
    <circle cx="126" cy="140" r="52" fill="#ffffff14"/>
    <text x="126" y="152" text-anchor="middle" fill="#ffffffdd" font-family="system-ui,sans-serif" font-size="38" font-weight="800">${esc(badge)}</text>
    <text x="20" y="38" fill="#ffffff" font-family="system-ui,sans-serif" font-size="16" font-weight="800">${esc(title).slice(0, 18)}</text>
    <text x="20" y="264" fill="#ffffffcc" font-family="system-ui,sans-serif" font-size="13" font-weight="700">${esc(sub).slice(0, 26)}</text>
    <rect x="20" y="284" width="120" height="8" rx="4" fill="#ffffff30"/>
    <rect x="20" y="302" width="180" height="8" rx="4" fill="#ffffff20"/>
    <rect x="20" y="320" width="90" height="6" rx="3" fill="#ffffff18"/>
  </svg>`;
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

const OP_PALETTE = {
  Red: ['#7a1f24', '#2a1216'],
  Blue: ['#1a3d72', '#101d35'],
  Green: ['#195a3d', '#0f261c'],
  Purple: ['#4d2570', '#1d122d'],
  Black: ['#2c2c38', '#14141b'],
  Yellow: ['#7a5e18', '#2a210d'],
};

const PKM_PALETTE = {
  Fire: ['#7f2a1a', '#2b130f'],
  Water: ['#194c7a', '#0e2033'],
  Grass: ['#1f5e2c', '#102615'],
  Lightning: ['#7c6514', '#2a230b'],
  Psychic: ['#5d256b', '#22102a'],
  Colorless: ['#3a3742', '#19171e'],
};

const ONE_PIECE_ROWS = [
  ['P-L01', 'Red Captain', 'leader', 0, ['Red'], { power: 5000, life: 5 }, '900101', 'PRV-L01', 'Harbor Dawn', 'L'],
  ['P-L02', 'Blue Navigator', 'leader', 0, ['Blue'], { power: 5000, life: 5 }, '900102', 'PRV-L02', 'Harbor Dawn', 'L'],
  ['P-L03', 'Crimson Tactician', 'leader', 0, ['Red', 'Purple'], { power: 5000, life: 4 }, '900103', 'PRV-L03', 'Iron Tide', 'L'],
  ['P-001', 'Deckhand Scout', 'character', 1, ['Red'], { power: 2000 }, '900110', 'PRV-001', 'Harbor Dawn', 'C'],
  ['P-002', 'Flare Striker', 'character', 2, ['Red'], { power: 4000 }, '900111', 'PRV-002', 'Harbor Dawn', 'C'],
  ['P-003', 'Ember Brawler', 'character', 3, ['Red'], { power: 5000 }, '900112', 'PRV-003', 'Harbor Dawn', 'C'],
  ['P-004', 'Blaze First Mate', 'character', 4, ['Red'], { power: 6000 }, '900113', 'PRV-004', 'Harbor Dawn', 'C'],
  ['P-005', 'Scarlet Veteran', 'character', 5, ['Red'], { power: 6000 }, '900114', 'PRV-005', 'Harbor Dawn', 'C'],
  ['P-006', 'Crimson Ace', 'character', 7, ['Red'], { power: 8000 }, '900115', 'PRV-006', 'Harbor Dawn', 'C'],
  ['P-007', 'Sunburst Guard', 'event', 1, ['Red'], {}, '900116', 'PRV-007', 'Harbor Dawn', 'E'],
  ['P-008', 'Flaming Volley', 'event', 2, ['Red'], {}, '900117', 'PRV-008', 'Harbor Dawn', 'E'],
  ['P-009', 'Red Harbor', 'stage', 1, ['Red'], {}, '900118', 'PRV-009', 'Harbor Dawn', 'S'],
  ['P-010', 'Tide Watcher', 'character', 1, ['Blue'], { power: 2000 }, '900120', 'PRV-010', 'Iron Tide', 'C'],
  ['P-011', 'Deep Diver', 'character', 3, ['Blue'], { power: 4000 }, '900121', 'PRV-011', 'Iron Tide', 'C'],
  ['P-012', 'Coral Strategist', 'character', 4, ['Blue'], { power: 5000 }, '900122', 'PRV-012', 'Iron Tide', 'C'],
  ['P-013', 'Maelstrom Hook', 'event', 2, ['Blue'], {}, '900123', 'PRV-013', 'Iron Tide', 'E'],
  ['P-014', 'Wind Runner', 'character', 2, ['Green'], { power: 3000 }, '900124', 'PRV-014', 'Iron Tide', 'C'],
  ['P-015', 'Iron Anchor', 'character', 5, ['Purple'], { power: 6000 }, '900125', 'PRV-015', 'Iron Tide', 'C'],
  ['P-016', 'Night Smuggler', 'character', 3, ['Black'], { power: 4000 }, '900126', 'PRV-016', 'Iron Tide', 'C'],
  ['P-017', 'Solar Bell', 'event', 2, ['Yellow'], {}, '900127', 'PRV-017', 'Iron Tide', 'E'],
  ['P-018', 'Rookie Lookout', 'character', 1, ['Red'], { power: 1000 }, '900128', 'PRV-018', 'Iron Tide', 'C'],
  ['P-019', 'Cannon Crew', 'character', 2, ['Red'], { power: 3000 }, '900129', 'PRV-019', 'Iron Tide', 'C'],
  ['P-020', 'Harbor Smith', 'character', 3, ['Red'], { power: 4000 }, '900130', 'PRV-020', 'Iron Tide', 'C'],
  ['P-021', 'Storm Captain', 'character', 6, ['Red'], { power: 7000 }, '900131', 'PRV-021', 'Iron Tide', 'C'],
  ['P-022', 'Anchor Slam', 'event', 3, ['Red'], {}, '900132', 'PRV-022', 'Iron Tide', 'E'],
  ['P-023', 'Reef Outpost', 'stage', 2, ['Blue'], {}, '900133', 'PRV-023', 'Iron Tide', 'S'],
];

const POKEMON_ROWS = [
  ['PK-001', 'Ember Pup', 'pokemon', 1, ['Fire'], { hp: 70, stage: 'Basic', type: 'Fire' }, '910101', '001/090', 'Cinder Isle', 'P'],
  ['PK-002', 'Ember Hound', 'pokemon', 2, ['Fire'], { hp: 110, stage: 'Stage 1', type: 'Fire' }, '910102', '002/090', 'Cinder Isle', 'P'],
  ['PK-003', 'Blaze Drake', 'pokemon', 3, ['Fire'], { hp: 220, stage: 'Stage 2', type: 'Fire' }, '910103', '003/090', 'Cinder Isle', 'P'],
  ['PK-004', 'Tide Cub', 'pokemon', 1, ['Water'], { hp: 60, stage: 'Basic', type: 'Water' }, '910104', '012/090', 'Cinder Isle', 'P'],
  ['PK-005', 'Reef Lynx', 'pokemon', 2, ['Water'], { hp: 120, stage: 'Stage 1', type: 'Water' }, '910105', '013/090', 'Cinder Isle', 'P'],
  ['PK-006', 'Moss Beetle', 'pokemon', 1, ['Grass'], { hp: 80, stage: 'Basic', type: 'Grass' }, '910106', '021/090', 'Cinder Isle', 'P'],
  ['PK-007', 'Spark Finch', 'pokemon', 1, ['Lightning'], { hp: 70, stage: 'Basic', type: 'Lightning' }, '910107', '030/090', 'Cinder Isle', 'P'],
  ['PK-008', 'Gloom Sprite', 'pokemon', 1, ['Psychic'], { hp: 60, stage: 'Basic', type: 'Psychic' }, '910108', '041/090', 'Cinder Isle', 'P'],
  ['PK-009', 'Trail Guide', 'trainer', 0, ['Colorless'], { subtype: 'Supporter' }, '910110', '060/090', 'Cinder Isle', 'T'],
  ['PK-010', 'Quick Net', 'trainer', 0, ['Colorless'], { subtype: 'Item' }, '910111', '061/090', 'Cinder Isle', 'T'],
  ['PK-011', 'Switch Horn', 'trainer', 0, ['Colorless'], { subtype: 'Item' }, '910112', '062/090', 'Cinder Isle', 'T'],
  ['PK-012', 'Field Camp', 'trainer', 0, ['Colorless'], { subtype: 'Stadium' }, '910113', '063/090', 'Cinder Isle', 'T'],
  ['PK-013', 'Prime Belt', 'trainer', 0, ['Colorless'], { subtype: 'Item', ace_spec: true }, '910114', '064/090', 'Cinder Isle', 'T'],
  ['PK-014', 'Fire Energy', 'energy', 0, ['Fire'], { basic: true }, '910120', '081/090', 'Cinder Isle', 'E'],
  ['PK-015', 'Water Energy', 'energy', 0, ['Water'], { basic: true }, '910121', '082/090', 'Cinder Isle', 'E'],
  ['PK-016', 'Lightning Energy', 'energy', 0, ['Lightning'], { basic: true }, '910122', '083/090', 'Cinder Isle', 'E'],
];

function buildPayload(game, rows, palette) {
  const fields = ['key', 'name', 'kind', 'cost', 'colors', 'stats', 'cardId', 'number', 'set', 'image', 'printings'];
  const cards = rows.map(([key, name, kind, cost, colors, stats, cardId, number, set, badge]) => {
    const [a, b] = palette[colors[0]] || ['#2c2c38', '#14141b'];
    const img = cardSvgDataUri(name, `${number} · ${set}`, a, b, badge);
    const altImg = cardSvgDataUri(name, `${number} · Alt Foil`, b, a, `${badge}★`);
    return [
      key, name, kind, cost, colors, stats, cardId, number, set, img,
      [[cardId, number, set, img], [`${cardId}9`, `${number}-ALT`, `${set} Foil`, altImg]],
    ];
  });
  return { game, version: 'preview-v1', count: cards.length, fields, cards };
}

export function previewDeckCardsPayload(game) {
  if (game === 'pokemon') return buildPayload('pokemon', POKEMON_ROWS, PKM_PALETTE);
  if (game === 'one_piece') return buildPayload('one_piece', ONE_PIECE_ROWS, OP_PALETTE);
  return null;
}

const PREVIEW_PRICES = {
  '900101': 1800, '900102': 1400, '900103': 2600,
  '900110': 220, '900111': 350, '900112': 480, '900113': 620, '900114': 900, '900115': 2400,
  '900116': 160, '900117': 280, '900118': 310, '900120': 190, '900121': 420, '900122': 700,
  '900123': 240, '900124': 300, '900125': 850, '900126': 520, '900127': 410,
  '900128': 140, '900129': 260, '900130': 380, '900131': 1500, '900132': 320, '900133': 450,
  '910101': 120, '910102': 240, '910103': 1950, '910104': 110, '910105': 260,
  '910106': 130, '910107': 160, '910108': 180, '910110': 210, '910111': 190,
  '910112': 150, '910113': 320, '910114': 2800, '910120': 40, '910121': 40, '910122': 40,
};

export function previewPriceMap(cardIds = []) {
  const out = {};
  for (const id of cardIds) {
    const key = String(id);
    if (PREVIEW_PRICES[key]) out[key] = PREVIEW_PRICES[key];
  }
  return out;
}

export function previewOwnedCounts() {
  return new Map([
    ['900101', 1], ['900110', 4], ['900111', 2], ['900112', 4], ['900116', 3],
    ['910101', 4], ['910102', 2], ['910110', 4], ['910120', 8],
  ]);
}

export function previewListingsFor(cardId) {
  const price = PREVIEW_PRICES[String(cardId)];
  if (!price) return [];
  // Intentionally leave a couple of cards out of stock so "Buy missing" reports gaps.
  if (String(cardId) === '900115' || String(cardId) === '910114') return [];
  return [{
    id: `prev-listing-${cardId}`,
    cardId: String(cardId),
    sellerName: 'HarborCards',
    sellerCountry: 'DK',
    condition: 'NM',
    language: 'EN',
    pricePkn: price,
    quantityAvailable: 4,
    sellerAcceptsPkn: true,
    status: 'active',
  }];
}

function opItem(key, cardId, name, number, set, section, qty) {
  const row = ONE_PIECE_ROWS.find((r) => r[0] === key);
  const img = row ? cardSvgDataUri(row[1], `${row[7]} · ${row[8]}`, ...(OP_PALETTE[row[4][0]] || ['#2c2c38', '#14141b']), row[9]) : '';
  return { key, cardId, name, number, set, image: img, section, qty };
}

function pkmItem(key, cardId, name, number, set, section, qty) {
  const row = POKEMON_ROWS.find((r) => r[0] === key);
  const img = row ? cardSvgDataUri(row[1], `${row[7]} · ${row[8]}`, ...(PKM_PALETTE[row[4][0]] || ['#2c2c38', '#14141b']), row[9]) : '';
  return { key, cardId, name, number, set, image: img, section, qty };
}

export function createPreviewDecks() {
  const now = new Date().toISOString();
  return [
    {
      id: 'prev-op-rush',
      rev: 2,
      game: 'one_piece',
      name: 'Red Harbor Rush',
      format: 'standard',
      note: '',
      cover: null,
      shareId: 'preview-red-rush',
      createdAt: now,
      updatedAt: now,
      items: [
        opItem('P-L01', '900101', 'Red Captain', 'PRV-L01', 'Harbor Dawn', 'leader', 1),
        opItem('P-001', '900110', 'Deckhand Scout', 'PRV-001', 'Harbor Dawn', 'main', 4),
        opItem('P-002', '900111', 'Flare Striker', 'PRV-002', 'Harbor Dawn', 'main', 4),
        opItem('P-003', '900112', 'Ember Brawler', 'PRV-003', 'Harbor Dawn', 'main', 4),
        opItem('P-004', '900113', 'Blaze First Mate', 'PRV-004', 'Harbor Dawn', 'main', 4),
        opItem('P-005', '900114', 'Scarlet Veteran', 'PRV-005', 'Harbor Dawn', 'main', 4),
        opItem('P-006', '900115', 'Crimson Ace', 'PRV-006', 'Harbor Dawn', 'main', 4),
        opItem('P-007', '900116', 'Sunburst Guard', 'PRV-007', 'Harbor Dawn', 'main', 4),
        opItem('P-008', '900117', 'Flaming Volley', 'PRV-008', 'Harbor Dawn', 'main', 4),
        opItem('P-009', '900118', 'Red Harbor', 'PRV-009', 'Harbor Dawn', 'main', 2),
        opItem('P-018', '900128', 'Rookie Lookout', 'PRV-018', 'Iron Tide', 'main', 4),
        opItem('P-019', '900129', 'Cannon Crew', 'PRV-019', 'Iron Tide', 'main', 4),
        opItem('P-020', '900130', 'Harbor Smith', 'PRV-020', 'Iron Tide', 'main', 4),
        opItem('P-021', '900131', 'Storm Captain', 'PRV-021', 'Iron Tide', 'main', 4),
        opItem('P-022', '900132', 'Anchor Slam', 'PRV-022', 'Iron Tide', 'bench', 2),
      ],
    },
    {
      id: 'prev-pkm-ember',
      rev: 1,
      game: 'pokemon',
      name: 'Cinder Isle Blaze',
      format: 'standard',
      note: '',
      cover: null,
      shareId: null,
      createdAt: now,
      updatedAt: now,
      items: [
        pkmItem('PK-001', '910101', 'Ember Pup', '001/090', 'Cinder Isle', 'main', 4),
        pkmItem('PK-002', '910102', 'Ember Hound', '002/090', 'Cinder Isle', 'main', 3),
        pkmItem('PK-003', '910103', 'Blaze Drake', '003/090', 'Cinder Isle', 'main', 3),
        pkmItem('PK-009', '910110', 'Trail Guide', '060/090', 'Cinder Isle', 'main', 4),
        pkmItem('PK-010', '910111', 'Quick Net', '061/090', 'Cinder Isle', 'main', 4),
        pkmItem('PK-011', '910112', 'Switch Horn', '062/090', 'Cinder Isle', 'main', 4),
        pkmItem('PK-012', '910113', 'Field Camp', '063/090', 'Cinder Isle', 'main', 2),
        pkmItem('PK-013', '910114', 'Prime Belt', '064/090', 'Cinder Isle', 'main', 1),
        pkmItem('PK-014', '910120', 'Fire Energy', '081/090', 'Cinder Isle', 'main', 12),
      ],
    },
    {
      id: 'prev-op-blue',
      rev: 1,
      game: 'one_piece',
      name: 'Blue Tide Control',
      format: 'standard',
      note: '',
      cover: null,
      shareId: null,
      createdAt: now,
      updatedAt: now,
      items: [
        opItem('P-L02', '900102', 'Blue Navigator', 'PRV-L02', 'Harbor Dawn', 'leader', 1),
        opItem('P-010', '900120', 'Tide Watcher', 'PRV-010', 'Iron Tide', 'main', 4),
        opItem('P-011', '900121', 'Deep Diver', 'PRV-011', 'Iron Tide', 'main', 4),
        opItem('P-012', '900122', 'Coral Strategist', 'PRV-012', 'Iron Tide', 'main', 4),
        opItem('P-013', '900123', 'Maelstrom Hook', 'PRV-013', 'Iron Tide', 'main', 4),
        opItem('P-023', '900133', 'Reef Outpost', 'PRV-023', 'Iron Tide', 'main', 3),
      ],
    },
    // Extra decks so search and game filter appear automatically (8+ decks) in preview.
    { id: 'prev-op-04', rev: 1, game: 'one_piece', name: 'Crimson Midrange', format: 'standard', items: [opItem('P-L03', '900103', 'Crimson Tactician', 'PRV-L03', 'Iron Tide', 'leader', 1), opItem('P-004', '900113', 'Blaze First Mate', 'PRV-004', 'Harbor Dawn', 'main', 4), opItem('P-015', '900125', 'Iron Anchor', 'PRV-015', 'Iron Tide', 'main', 4)], shareId: null, createdAt: now, updatedAt: now },
    { id: 'prev-pkm-05', rev: 1, game: 'pokemon', name: 'Reef Tide', format: 'standard', items: [pkmItem('PK-004', '910104', 'Tide Cub', '012/090', 'Cinder Isle', 'main', 4), pkmItem('PK-005', '910105', 'Reef Lynx', '013/090', 'Cinder Isle', 'main', 4), pkmItem('PK-015', '910121', 'Water Energy', '082/090', 'Cinder Isle', 'main', 10)], shareId: null, createdAt: now, updatedAt: now },
    { id: 'prev-op-06', rev: 1, game: 'one_piece', name: 'Harbor Test', format: 'standard', items: [opItem('P-L01', '900101', 'Red Captain', 'PRV-L01', 'Harbor Dawn', 'leader', 1), opItem('P-001', '900110', 'Deckhand Scout', 'PRV-001', 'Harbor Dawn', 'main', 4), opItem('P-014', '900124', 'Wind Runner', 'PRV-014', 'Iron Tide', 'main', 2)], shareId: null, createdAt: now, updatedAt: now },
    { id: 'prev-pkm-07', rev: 1, game: 'pokemon', name: 'Spark Box', format: 'expanded', items: [pkmItem('PK-007', '910107', 'Spark Finch', '030/090', 'Cinder Isle', 'main', 4), pkmItem('PK-016', '910122', 'Lightning Energy', '083/090', 'Cinder Isle', 'main', 8)], shareId: null, createdAt: now, updatedAt: now },
    { id: 'prev-pkm-08', rev: 1, game: 'pokemon', name: 'Moss Starter', format: 'standard', items: [pkmItem('PK-006', '910106', 'Moss Beetle', '021/090', 'Cinder Isle', 'main', 4), pkmItem('PK-009', '910110', 'Trail Guide', '060/090', 'Cinder Isle', 'main', 4)], shareId: null, createdAt: now, updatedAt: now },
  ];
}

export function createPreviewDeckApi(initialDecks = createPreviewDecks()) {
  const rows = new Map(initialDecks.map((d) => [d.id, structuredClone(d)]));
  let seq = 100;
  return {
    async list() {
      const decks = [...rows.values()].map((d) => ({
        id: d.id,
        rev: d.rev,
        game: d.game,
        name: d.name,
        format: d.format,
        cover: d.cover,
        shareId: d.shareId,
        createdAt: d.createdAt,
        updatedAt: d.updatedAt,
        count: d.items.reduce((s, i) => s + (i.section === 'bench' ? 0 : i.qty), 0),
        unique: d.items.length,
        fan: d.items.slice(0, 3).map((i) => i.cardId),
      }));
      return { decks };
    },
    async get(id) {
      const deck = rows.get(String(id));
      if (!deck) {
        const err = new Error('Deck not found');
        err.status = 404;
        err.code = 'not_found';
        throw err;
      }
      return { deck: structuredClone(deck) };
    },
    async getShared(shareId) {
      for (const d of rows.values()) {
        if (d.shareId && d.shareId === String(shareId)) {
          return { deck: structuredClone(d) };
        }
      }
      const err = new Error('Shared deck not found');
      err.status = 404;
      err.code = 'not_found';
      throw err;
    },
    async save({ id, key, rev, deck }) {
      const now = new Date().toISOString();
      if (id && rows.has(String(id))) {
        const cur = rows.get(String(id));
        if (rev !== undefined && Number(rev) !== Number(cur.rev)) {
          const err = new Error('Deck changed elsewhere');
          err.status = 409;
          err.code = 'deck_changed';
          err.body = { error: 'deck_changed', deck: structuredClone(cur) };
          throw err;
        }
        const saved = { ...structuredClone(deck), id: cur.id, rev: cur.rev + 1, updatedAt: now };
        rows.set(cur.id, saved);
        return { deck: structuredClone(saved) };
      }
      const newId = key ? `prev-${String(key).slice(0, 40)}` : `prev-${seq += 1}`;
      const saved = { ...structuredClone(deck), id: newId, rev: 1, createdAt: now, updatedAt: now };
      rows.set(newId, saved);
      return { deck: structuredClone(saved) };
    },
    async remove({ id }) {
      rows.delete(String(id));
      return { ok: true };
    },
    async share({ id, shared }) {
      const cur = rows.get(String(id));
      if (!cur) throw Object.assign(new Error('Deck not found'), { status: 404 });
      cur.shareId = shared ? (cur.shareId || `share-${Math.random().toString(36).slice(2, 10)}`) : null;
      cur.rev += 1;
      cur.updatedAt = new Date().toISOString();
      return { deck: structuredClone(cur) };
    },
  };
}
