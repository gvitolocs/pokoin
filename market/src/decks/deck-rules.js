/**
 * Deck construction rules as data for every supported game, plus card section
 * routing, deck checking, and next-step messaging. Nothing here blocks saving.
 */

const BASIC_ENERGY_NAMES = new Set([
  'grass energy',
  'fire energy',
  'water energy',
  'lightning energy',
  'psychic energy',
  'fighting energy',
  'darkness energy',
  'metal energy',
  'fairy energy',
  'colorless energy',
  'dragon energy',
  'basic grass energy',
  'basic fire energy',
  'basic water energy',
  'basic lightning energy',
  'basic psychic energy',
  'basic fighting energy',
  'basic darkness energy',
  'basic metal energy',
  'basic fairy energy',
]);

const BASIC_LAND_NAMES = new Set([
  'plains',
  'island',
  'swamp',
  'mountain',
  'forest',
  'wastes',
  'snow-covered plains',
  'snow-covered island',
  'snow-covered swamp',
  'snow-covered mountain',
  'snow-covered forest',
]);

function norm(value) {
  return String(value ?? '').trim().toLowerCase();
}

function cardStats(card) {
  return (card && typeof card.stats === 'object' && card.stats) ? card.stats : {};
}

function cardKind(card) {
  return norm(card?.kind);
}

const NEUTRAL_COLOURS = new Set(['colorless', 'colourless', 'neutral']);

function isNeutralColour(colour) {
  return NEUTRAL_COLOURS.has(norm(colour));
}

function cardColours(card) {
  const raw = card?.colors ?? card?.colours ?? cardStats(card).colors ?? cardStats(card).colours ?? cardStats(card).domains;
  if (Array.isArray(raw)) return raw.map((c) => String(c).trim()).filter(Boolean);
  if (typeof raw === 'string' && raw.trim()) return [raw.trim()];
  return [];
}

function cardTags(card) {
  const s = cardStats(card);
  const out = [];
  for (const field of [s.tags, s.subtypes, s.traits, s.triggers, s.supertypes, s.types, card?.tags]) {
    if (Array.isArray(field)) {
      for (const v of field) out.push(norm(v));
    } else if (typeof field === 'string' && field.trim()) {
      out.push(...field.split(/[,/|]+/).map(norm).filter(Boolean));
    }
  }
  return out;
}

function hasTag(card, target) {
  const needle = norm(target);
  const s = cardStats(card);
  if (s[needle] === true) return true;
  if (norm(s.rule) === needle || norm(s.keyword) === needle) return true;
  if (norm(s.category) === needle || norm(s.trigger) === needle) return true;
  return cardTags(card).includes(needle);
}

function baseNumber(card) {
  const raw = String(card?.key ?? card?.number ?? '').trim().toUpperCase();
  if (!raw) return norm(card?.name);
  // Use canonical key so printed number endings do not split copies; still fold explicit alt suffixes.
  return raw.split(/\s+/)[0].replace(/_[A-Z0-9]+$/i, '').replace(/-(?:ALT|SPR|PAR|P\d+)$/i, '');
}

function fullName(card) {
  const name = String(card?.name ?? '').trim();
  const s = cardStats(card);
  const sub = String(card?.subtitle ?? s.subtitle ?? s.version ?? '').trim();
  if (sub && !name.toLowerCase().includes(sub.toLowerCase())) {
    return `${name} - ${sub}`.toLowerCase();
  }
  return name.toLowerCase();
}

function pitchSuffix(card) {
  const s = cardStats(card);
  if (s.pitch !== undefined && s.pitch !== null && s.pitch !== '') {
    const p = norm(s.pitch);
    if (p === '1' || p === 'r' || p === 'red') return 'red';
    if (p === '2' || p === 'y' || p === 'yellow') return 'yellow';
    if (p === '3' || p === 'b' || p === 'blue') return 'blue';
    return p;
  }
  const m = String(card?.name ?? '').match(/\((red|yellow|blue)\)\s*$/i);
  return m ? m[1].toLowerCase() : '';
}

function nameWithoutPitch(card) {
  return String(card?.name ?? '')
    .replace(/\s*\((red|yellow|blue)\)\s*$/i, '')
    .trim()
    .toLowerCase();
}

function isBasicEnergy(card) {
  const s = cardStats(card);
  if (cardKind(card) !== 'energy' && !hasTag(card, 'energy')) return false;
  if (s.basic === true || s.isBasic === true || hasTag(card, 'basic')) return true;
  if (norm(s.stage) === 'basic' || norm(s.supertype) === 'basic') return true;
  return BASIC_ENERGY_NAMES.has(norm(card?.name));
}

function isBasicLand(card) {
  const s = cardStats(card);
  const isLand = cardKind(card) === 'land' || hasTag(card, 'land');
  if (isLand && (s.basic === true || s.isBasic === true || hasTag(card, 'basic') || norm(s.supertype) === 'basic')) {
    return true;
  }
  return BASIC_LAND_NAMES.has(norm(card?.name));
}

function isBasicPokemon(card) {
  if (cardKind(card) !== 'pokemon') return false;
  const s = cardStats(card);
  const stage = norm(s.stage ?? card?.stage);
  return stage === 'basic' || s.basic === true;
}

function isAceSpec(card) {
  const s = cardStats(card);
  if (s.aceSpec === true || s.ace_spec === true) return true;
  if (norm(s.rule).includes('ace spec')) return true;
  if (norm(s.rarity).includes('ace spec')) return true;
  return hasTag(card, 'ace spec') || hasTag(card, 'ace_spec') || hasTag(card, 'acespec');
}

function isRadiant(card) {
  const s = cardStats(card);
  if (s.radiant === true) return true;
  if (norm(s.rarity).includes('radiant')) return true;
  if (hasTag(card, 'radiant')) return true;
  return norm(card?.name).startsWith('radiant ');
}

function hasAnyNumberText(card) {
  const s = cardStats(card);
  if (s.anyNumber === true || s.any_number === true || s.unlimited === true) return true;
  const text = norm(s.text ?? card?.text ?? '');
  return /any number of copies|as many copies|include any number/.test(text);
}

function isTokenCard(card) {
  const s = cardStats(card);
  if (cardKind(card) === 'token' || s.token === true || hasTag(card, 'token')) return true;
  const name = norm(card?.name);
  return name === 'ex base' || name === 'ex resource';
}

function isTriggerCard(card) {
  const s = cardStats(card);
  return cardKind(card) === 'trigger'
    || Boolean(s.trigger && s.trigger !== false)
    || hasTag(card, 'trigger')
    || hasTag(card, 'heal')
    || hasTag(card, 'over')
    || hasTag(card, 'critical')
    || hasTag(card, 'draw')
    || hasTag(card, 'front');
}

function isSuperCombo(card) {
  const s = cardStats(card);
  return s.superCombo === true || hasTag(card, 'super combo') || hasTag(card, 'super_combo')
    || norm(s.keyword).includes('super combo') || norm(s.text).includes('super combo');
}

function isUltimate(card) {
  const s = cardStats(card);
  return s.ultimate === true || hasTag(card, 'ultimate') || norm(s.keyword).includes('ultimate');
}

function isDragonBall(card) {
  const s = cardStats(card);
  return s.dragonBall === true || hasTag(card, 'dragon ball') || hasTag(card, 'dragon_ball')
    || norm(card?.name).includes('[dragon ball]') || norm(s.traits).includes('dragon ball');
}

function cardTitleCode(card) {
  const s = cardStats(card);
  if (s.title) return norm(s.title);
  if (s.titleCode) return norm(s.titleCode);
  if (s.series) return norm(s.series);
  const num = String(card?.number ?? '').trim();
  const slash = num.indexOf('/');
  if (slash > 0) return norm(num.slice(0, slash));
  return norm(card?.set);
}

function cardNation(card) {
  const s = cardStats(card);
  if (s.nation) return norm(s.nation);
  const cols = cardColours(card);
  return cols.length ? norm(cols[0]) : '';
}

function cardClasses(card) {
  const s = cardStats(card);
  const raw = s.classes ?? s.class ?? card?.class;
  const list = Array.isArray(raw)
    ? raw
    : (typeof raw === 'string' && raw.trim() ? raw.split(/[,/]+/) : []);
  return list.map(norm).filter(Boolean);
}

function rarityCap(card, map) {
  const s = cardStats(card);
  const r = norm(s.rarity ?? card?.rarity);
  if (r && Object.prototype.hasOwnProperty.call(map, r)) return map[r];
  return null;
}

const SECTION_PRIORITY_FREE = [{ key: 'main', label: 'Main', min: 1, max: 200 }];

export const FALLBACK_RULES = Object.freeze({
  unruled: true,
  formats: Object.freeze([
    Object.freeze({
      id: 'free',
      name: 'Freeform',
      confirmed: false,
      unruled: true,
      sections: Object.freeze(SECTION_PRIORITY_FREE),
      copies: Object.freeze({ max: null, by: 'name' }),
    }),
  ]),
});

export const DECK_RULES = Object.freeze({
  pokemon: {
    formats: [
      {
        id: 'standard',
        name: 'Standard',
        confirmed: true,
        sections: [{ key: 'main', label: 'Main', min: 60, max: 60 }],
        subSections: [
          { key: 'pokemon', label: 'Pokémon' },
          { key: 'trainer', label: 'Trainer' },
          { key: 'energy', label: 'Energy' },
        ],
        copies: { max: 4, by: 'name' },
        unlimitedIf: 'basic_energy',
        groupCaps: [
          { code: 'ace_spec_limit', match: 'ace_spec', max: 1, level: 'error', label: 'ACE SPEC' },
          { code: 'radiant_limit', match: 'radiant', max: 1, level: 'note', label: 'Radiant' },
        ],
        requireBasicPokemon: true,
      },
      {
        id: 'expanded',
        name: 'Expanded',
        confirmed: true,
        sections: [{ key: 'main', label: 'Main', min: 60, max: 60 }],
        subSections: [
          { key: 'pokemon', label: 'Pokémon' },
          { key: 'trainer', label: 'Trainer' },
          { key: 'energy', label: 'Energy' },
        ],
        copies: { max: 4, by: 'name' },
        unlimitedIf: 'basic_energy',
        groupCaps: [
          { code: 'ace_spec_limit', match: 'ace_spec', max: 1, level: 'error', label: 'ACE SPEC' },
          { code: 'radiant_limit', match: 'radiant', max: 1, level: 'note', label: 'Radiant' },
        ],
        requireBasicPokemon: true,
      },
    ],
  },

  one_piece: {
    formats: [
      {
        id: 'standard',
        name: 'Standard',
        confirmed: true,
        sections: [
          { key: 'leader', label: 'Leader', min: 1, max: 1 },
          { key: 'main', label: 'Main', min: 50, max: 50 },
        ],
        fixed: { don: 10 },
        copies: { max: 4, by: 'number', scope: ['main'] },
        unlimitedIf: 'any_number',
        identity: { type: 'leader_colors', leaderSection: 'leader', level: 'error' },
      },
    ],
  },

  riftbound: {
    formats: [
      {
        id: 'standard',
        name: 'Standard',
        confirmed: false,
        sections: [
          { key: 'legend', label: 'Legend', min: 1, max: 1 },
          { key: 'champion', label: 'Champion', min: 1, max: 1, overflowTo: 'main' },
          { key: 'main', label: 'Main', min: 39, max: 39 },
          { key: 'runes', label: 'Runes', min: 12, max: 12 },
          { key: 'battlefields', label: 'Battlefields', min: 3, max: 3, uniqueNames: true },
          { key: 'side', label: 'Side', min: 0, max: 10 },
        ],
        combined: [{ keys: ['main', 'champion'], min: 40, max: 40, label: 'Main + Champion' }],
        copies: { max: 3, by: 'fullname', scope: ['main', 'champion'] },
        groupCaps: [
          { code: 'signature_limit', match: 'signature', max: 3, level: 'error', label: 'Signature' },
        ],
        identity: { type: 'leader_colors', leaderSection: 'legend', sections: ['main', 'champion', 'runes', 'side'], level: 'error' },
      },
    ],
  },

  magic: {
    formats: [
      {
        id: 'sixty',
        name: '60-Card',
        confirmed: true,
        sections: [
          { key: 'main', label: 'Main', min: 60, max: null },
          { key: 'side', label: 'Sideboard', min: 0, max: 15 },
        ],
        copies: { max: 4, by: 'name', scope: ['main', 'side'] },
        unlimitedIf: 'basic_land_or_any_number',
      },
      {
        id: 'commander',
        name: 'Commander',
        confirmed: true,
        sections: [
          { key: 'commander', label: 'Commander', min: 1, max: 2 },
          { key: 'main', label: 'Main', min: 98, max: 99 },
        ],
        combined: [{ keys: ['commander', 'main'], min: 100, max: 100, label: 'Deck' }],
        copies: { max: 1, by: 'name', scope: ['commander', 'main'] },
        unlimitedIf: 'basic_land_or_any_number',
      },
    ],
  },

  yugioh: {
    formats: [
      {
        id: 'advanced',
        name: 'Advanced',
        confirmed: true,
        sections: [
          { key: 'main', label: 'Main', min: 40, max: 60 },
          { key: 'extra', label: 'Extra', min: 0, max: 15 },
          { key: 'side', label: 'Side', min: 0, max: 15 },
        ],
        copies: { max: 3, by: 'name', scope: ['main', 'extra', 'side'] },
      },
    ],
  },

  lorcana: {
    formats: [
      {
        id: 'core',
        name: 'Core',
        confirmed: true,
        sections: [{ key: 'main', label: 'Main', min: 60, max: null }],
        copies: { max: 4, by: 'fullname', scope: ['main'] },
        identity: { type: 'max_colors', max: 2, label: 'inks', level: 'error' },
      },
      {
        id: 'infinity',
        name: 'Infinity',
        confirmed: true,
        sections: [{ key: 'main', label: 'Main', min: 60, max: null }],
        copies: { max: 4, by: 'fullname', scope: ['main'] },
        identity: { type: 'max_colors', max: 2, label: 'inks', level: 'error' },
      },
    ],
  },

  flesh_and_blood: {
    formats: [
      {
        id: 'classic',
        name: 'Classic Constructed',
        confirmed: true,
        sections: [
          { key: 'hero', label: 'Hero', min: 1, max: 1 },
          { key: 'main', label: 'Main', min: 60, max: 80 },
        ],
        copies: { max: 3, by: 'name_pitch', scope: ['main'] },
        identity: { type: 'hero_class', leaderSection: 'hero', level: 'note' },
      },
      {
        id: 'silver_age',
        name: 'Silver Age',
        confirmed: true,
        sections: [
          { key: 'hero', label: 'Hero', min: 1, max: 1 },
          { key: 'main', label: 'Main', min: 40, max: 55 },
        ],
        copies: { max: 2, by: 'name_pitch', scope: ['main'] },
        rarityOnly: { allowed: ['common', 'rare', 'token', 'basic'], level: 'note', label: 'common or rare' },
      },
    ],
  },

  digimon: {
    formats: [
      {
        id: 'standard',
        name: 'Standard',
        confirmed: true,
        sections: [
          { key: 'main', label: 'Main', min: 50, max: 50 },
          { key: 'eggs', label: 'Digi-Eggs', min: 0, max: 5 },
        ],
        copies: { max: 4, by: 'number', scope: ['main', 'eggs'] },
      },
    ],
  },

  dragon_ball_super: {
    formats: [
      {
        id: 'fusion_world',
        name: 'Fusion World',
        line: 'fusion_world',
        confirmed: true,
        sections: [
          { key: 'leader', label: 'Leader', min: 1, max: 1 },
          { key: 'main', label: 'Main', min: 50, max: 60 },
        ],
        copies: { max: 4, by: 'number', scope: ['main'] },
        groupCaps: [
          { code: 'super_combo_limit', match: 'super_combo', max: 4, level: 'error', label: 'Super Combo' },
        ],
        identity: { type: 'leader_colors', leaderSection: 'leader', level: 'error' },
      },
      {
        id: 'masters',
        name: 'Masters',
        line: 'masters',
        confirmed: true,
        sections: [
          { key: 'leader', label: 'Leader', min: 1, max: 1 },
          { key: 'main', label: 'Main', min: 50, max: 60 },
          { key: 'z', label: 'Z-Deck', min: 0, max: 10 },
        ],
        copies: { max: 4, by: 'number', scope: ['main', 'z'] },
        groupCaps: [
          { code: 'super_combo_limit', match: 'super_combo', max: 4, level: 'error', label: 'Super Combo' },
          { code: 'ultimate_limit', match: 'ultimate', max: 1, level: 'error', label: 'Ultimate' },
          { code: 'dragon_ball_limit', match: 'dragon_ball', max: 7, level: 'error', label: '[Dragon Ball]' },
        ],
      },
    ],
  },

  star_wars: {
    formats: [
      {
        id: 'premier',
        name: 'Premier',
        confirmed: true,
        sections: [
          { key: 'leader', label: 'Leader', min: 1, max: 1 },
          { key: 'base', label: 'Base', min: 1, max: 1 },
          { key: 'main', label: 'Main', min: 50, max: null },
          { key: 'side', label: 'Sideboard', min: 0, max: 10 },
        ],
        copies: { max: 3, by: 'fullname', scope: ['main', 'side'] },
        identity: { type: 'sw_aspects', leaderSections: ['leader', 'base'], level: 'note' },
      },
      {
        id: 'eternal',
        name: 'Eternal',
        confirmed: true,
        sections: [
          { key: 'leader', label: 'Leader', min: 1, max: 1 },
          { key: 'base', label: 'Base', min: 1, max: 1 },
          { key: 'main', label: 'Main', min: 50, max: null },
          { key: 'side', label: 'Sideboard', min: 0, max: 10 },
        ],
        copies: { max: 3, by: 'fullname', scope: ['main', 'side'] },
        identity: { type: 'sw_aspects', leaderSections: ['leader', 'base'], level: 'note' },
      },
      {
        id: 'twin_suns',
        name: 'Twin Suns',
        confirmed: true,
        sections: [
          { key: 'leader', label: 'Leaders', min: 2, max: 2 },
          { key: 'base', label: 'Base', min: 1, max: 1 },
          { key: 'main', label: 'Main', min: 80, max: null },
        ],
        copies: { max: 1, by: 'fullname', scope: ['main'] },
      },
    ],
  },

  gundam: {
    formats: [
      {
        id: 'standard',
        name: 'Standard',
        confirmed: true,
        sections: [
          { key: 'main', label: 'Main', min: 50, max: 50 },
          { key: 'resource', label: 'Resource', min: 10, max: 10 },
        ],
        copies: { max: 4, by: 'number', scope: ['main'] },
        disallowTokens: true,
        identity: { type: 'max_colors', max: 2, sections: ['main'], label: 'colours', level: 'error' },
      },
    ],
  },

  union_arena: {
    formats: [
      {
        id: 'standard',
        name: 'Standard',
        confirmed: true,
        sections: [
          { key: 'main', label: 'Main', min: 50, max: 50 },
          { key: 'ap', label: 'AP', min: 3, max: 3 },
        ],
        copies: { max: 4, by: 'number', scope: ['main'] },
        groupCaps: [
          { code: 'special_trigger_limit', match: 'special_trigger', max: 4, level: 'error', label: 'Special trigger' },
          { code: 'color_trigger_limit', match: 'color_trigger', max: 4, level: 'error', label: 'Color trigger' },
          { code: 'final_trigger_limit', match: 'final_trigger', max: 4, level: 'error', label: 'Final trigger' },
        ],
        identity: { type: 'single_title', sections: ['main'], level: 'error' },
      },
    ],
  },

  vanguard: {
    formats: [
      {
        id: 'standard',
        name: 'Standard',
        confirmed: false,
        sections: [
          { key: 'ride', label: 'Ride Deck', min: 4, max: 5 },
          { key: 'main', label: 'Main', min: 50, max: 50 },
        ],
        copies: { max: 4, by: 'name', scope: ['main', 'ride'] },
        groupCaps: [
          { code: 'trigger_limit', match: 'trigger', max: 16, level: 'error', label: 'Trigger' },
          { code: 'heal_limit', match: 'heal', max: 4, level: 'error', label: 'Heal trigger' },
          { code: 'over_limit', match: 'over', max: 1, level: 'error', label: 'Over trigger' },
          { code: 'sentinel_limit', match: 'sentinel', max: 4, level: 'error', label: 'Sentinel' },
        ],
        identity: { type: 'single_nation', sections: ['main', 'ride'], level: 'note' },
      },
    ],
  },

  battle_spirits_saga: {
    formats: [
      {
        id: 'standard',
        name: 'Standard',
        confirmed: true,
        sections: [{ key: 'main', label: 'Main', min: 50, max: 60 }],
        copies: { max: 4, by: 'name', scope: ['main'] },
      },
    ],
  },

  weiss_schwarz: {
    formats: [
      {
        id: 'standard',
        name: 'Standard',
        confirmed: false,
        sections: [{ key: 'main', label: 'Main', min: 50, max: 50 }],
        copies: { max: 4, by: 'name', scope: ['main'] },
        groupCaps: [
          { code: 'climax_limit', match: 'climax', max: 8, level: 'error', label: 'Climax' },
        ],
        identity: { type: 'single_title', sections: ['main'], level: 'note' },
      },
    ],
  },

  final_fantasy: {
    formats: [
      {
        id: 'standard',
        name: 'Standard',
        confirmed: true,
        sections: [
          { key: 'main', label: 'Main', min: 50, max: 50 },
          { key: 'lb', label: 'LB', min: 0, max: 8 },
        ],
        copies: { max: 3, by: 'number', scope: ['main', 'lb'] },
      },
    ],
  },

  shadowverse_evolve: {
    formats: [
      {
        id: 'standard',
        name: 'Standard',
        confirmed: false,
        sections: [
          { key: 'leader', label: 'Leader', min: 1, max: 1 },
          { key: 'main', label: 'Main', min: 40, max: 50 },
          { key: 'evolve', label: 'Evolve', min: 0, max: 10 },
        ],
        copies: { max: 3, by: 'name', perSection: true, scope: ['main', 'evolve'] },
        identity: { type: 'leader_class_or_neutral', leaderSection: 'leader', sections: ['main', 'evolve'], level: 'error' },
      },
    ],
  },

  grand_archive: {
    formats: [
      {
        id: 'standard',
        name: 'Standard',
        confirmed: true,
        sections: [
          { key: 'material', label: 'Material', min: 1, max: 12 },
          { key: 'main', label: 'Main', min: 60, max: null },
          { key: 'side', label: 'Sideboard', min: 0, max: 15 },
        ],
        copies: { max: 4, by: 'name', scope: ['material', 'main', 'side'], bySection: { material: 1 } },
      },
    ],
  },

  sorcery: {
    formats: [
      {
        id: 'constructed',
        name: 'Constructed',
        confirmed: true,
        sections: [
          { key: 'avatar', label: 'Avatar', min: 1, max: 1 },
          { key: 'spellbook', label: 'Spellbook', min: 60, max: null },
          { key: 'atlas', label: 'Atlas', min: 30, max: null },
        ],
        copies: {
          by: 'name',
          scope: ['spellbook', 'atlas'],
          byRarity: { ordinary: 4, exceptional: 3, elite: 2, unique: 1 },
        },
      },
    ],
  },
});

export function getGameRules(gameId) {
  return DECK_RULES[norm(gameId)] || FALLBACK_RULES;
}

export function getFormatRules(gameId, formatId) {
  const rules = getGameRules(gameId);
  const fid = norm(formatId);
  if (fid) {
    const found = rules.formats.find((f) => norm(f.id) === fid);
    if (found) return found;
  }
  return rules.formats[0];
}

export function defaultFormat(gameId) {
  return getGameRules(gameId).formats[0].id;
}

/**
 * Resolve a format object from either a format object, a game rules object
 * (`{ formats: [...] }`), or a game id string.
 */
function resolveFormat(formatOrRules) {
  if (!formatOrRules) return FALLBACK_RULES.formats[0];
  if (typeof formatOrRules === 'string') return getFormatRules(formatOrRules);
  if (Array.isArray(formatOrRules.sections)) return formatOrRules;
  if (Array.isArray(formatOrRules.formats) && formatOrRules.formats.length) return formatOrRules.formats[0];
  return FALLBACK_RULES.formats[0];
}

export function ruleCopyKey(card, by = 'name') {
  switch (by) {
    case 'number':
      return baseNumber(card);
    case 'fullname':
      return fullName(card);
    case 'name_pitch': {
      const p = pitchSuffix(card);
      const base = nameWithoutPitch(card);
      return p ? `${base}::${p}` : base;
    }
    case 'name':
    default:
      return norm(card?.name ?? card?.key);
  }
}

function sectionKeysSet(format) {
  return new Set((format.sections || []).map((s) => s.key));
}

function countInDeckSection(deck, sectionKey) {
  if (!deck || !Array.isArray(deck.items)) return 0;
  let total = 0;
  const target = norm(sectionKey);
  for (const item of deck.items) {
    if (norm(item?.section) !== target) continue;
    total += Math.max(0, Math.trunc(Number(item?.qty) || 0));
  }
  return total;
}

function applySectionOverflow(sectionKey, format, deck) {
  if (!deck || !sectionKey) return sectionKey;
  const sec = (format.sections || []).find((s) => s.key === sectionKey);
  if (!sec || sec.max !== 1) return sectionKey;
  // A one-card section whose cards are also legal in another section overflows once filled.
  let fallback = sec.overflowTo || '';
  if (!fallback && Array.isArray(format.combined)) {
    for (const combo of format.combined) {
      if (Array.isArray(combo.keys) && combo.keys.includes(sectionKey)) {
        const other = combo.keys.find((k) => k !== sectionKey);
        if (other) { fallback = other; break; }
      }
    }
  }
  if (!fallback) return sectionKey;
  return countInDeckSection(deck, sectionKey) >= sec.max ? fallback : sectionKey;
}

/**
 * Route a card to the right section key for the given format (or rules object).
 * When `deck` is given, a one-card section whose cards are also legal elsewhere
 * (e.g. Riftbound champion) overflows into that section once occupied.
 */
export function sectionFor(card, formatOrRules, deck = null) {
  const format = resolveFormat(formatOrRules);
  const keys = sectionKeysSet(format);
  const kind = cardKind(card);
  const s = cardStats(card);

  // Leader / Hero / Legend / Avatar / Commander
  if (keys.has('leader') && (kind === 'leader' || hasTag(card, 'leader'))) return applySectionOverflow('leader', format, deck);
  if (keys.has('hero') && (kind === 'hero' || hasTag(card, 'hero'))) return applySectionOverflow('hero', format, deck);
  if (keys.has('legend') && (kind === 'legend' || hasTag(card, 'legend'))) return applySectionOverflow('legend', format, deck);
  if (keys.has('avatar') && (kind === 'avatar' || hasTag(card, 'avatar'))) return applySectionOverflow('avatar', format, deck);
  if (keys.has('base') && (kind === 'base' || hasTag(card, 'base'))) return applySectionOverflow('base', format, deck);

  // Riftbound specific
  if (keys.has('champion') && (kind === 'champion' || hasTag(card, 'champion'))) return applySectionOverflow('champion', format, deck);
  if (keys.has('runes') && (kind === 'rune' || kind === 'runes' || hasTag(card, 'rune'))) return 'runes';
  if (keys.has('battlefields') && (kind === 'battlefield' || kind === 'battlefields' || hasTag(card, 'battlefield'))) return 'battlefields';

  // Yu-Gi-Oh! Extra deck
  if (keys.has('extra')) {
    const extraType = ['fusion', 'synchro', 'xyz', 'link'];
    if (extraType.some((t) => kind.includes(t) || norm(s.frameType).includes(t) || hasTag(card, t))) {
      return 'extra';
    }
  }

  // Digimon Digi-Egg
  if (keys.has('eggs')) {
    if (kind.includes('egg') || kind === 'digitama' || hasTag(card, 'digi-egg') || hasTag(card, 'egg')) {
      return 'eggs';
    }
  }

  // Dragon Ball Super Masters Z-Deck
  if (keys.has('z')) {
    if (kind === 'z' || kind.startsWith('z-') || hasTag(card, 'z-deck')) {
      return 'z';
    }
  }

  // Gundam Resource
  if (keys.has('resource') && (kind === 'resource' || hasTag(card, 'resource'))) return 'resource';

  // Union Arena AP
  if (keys.has('ap') && (kind === 'ap' || kind === 'action point' || hasTag(card, 'ap'))) return 'ap';

  // Vanguard Ride Deck
  if (keys.has('ride') && (kind === 'ride' || hasTag(card, 'ride') || s.rideDeck === true)) return 'ride';

  // Final Fantasy LB
  if (keys.has('lb') && (kind === 'lb' || hasTag(card, 'lb') || hasTag(card, 'limit break'))) return 'lb';

  // Shadowverse Evolve deck
  if (keys.has('evolve') && (kind === 'evolve' || kind === 'evolved' || hasTag(card, 'evolve') || s.evolved === true)) {
    return 'evolve';
  }

  // Grand Archive Material deck
  if (keys.has('material') && (kind === 'material' || hasTag(card, 'material') || s.material === true)) {
    return 'material';
  }

  // Sorcery Atlas / Spellbook
  if (keys.has('atlas') && (kind === 'site' || kind === 'atlas' || hasTag(card, 'site') || hasTag(card, 'atlas'))) {
    return 'atlas';
  }
  if (keys.has('spellbook')) return 'spellbook';

  if (keys.has('main')) return 'main';
  return format.sections[0]?.key || 'main';
}

/** Display group for games whose rule section is `main` but UI groups cards by kind. */
export function displayGroupFor(card, formatOrRules) {
  const format = resolveFormat(formatOrRules);
  if (Array.isArray(format.subSections) && format.subSections.length) {
    const kind = cardKind(card);
    if (format.subSections.some((g) => g.key === kind)) return kind;
    if (kind.includes('energy')) return 'energy';
    if (kind.includes('trainer') || kind.includes('supporter') || kind.includes('item') || kind.includes('stadium') || kind.includes('tool')) {
      return 'trainer';
    }
    if (kind.includes('pokemon')) return 'pokemon';
  }
  return sectionFor(card, format);
}

function lookupCard(item, index) {
  if (!index) return item;
  const byKey = index.byKey || (index instanceof Map ? index : null);
  const byCardId = index.byCardId || null;
  if (byKey instanceof Map) {
    const hit = byKey.get(item.key) || (byCardId instanceof Map ? byCardId.get(String(item.cardId)) : null);
    if (hit) return hit;
  } else if (index && typeof index === 'object') {
    const hit = index[item.key] || (item.cardId != null ? index[item.cardId] : null);
    if (hit) return hit;
  }
  return item;
}

function effectiveSection(item, format) {
  const sec = norm(item.section);
  const keys = sectionKeysSet(format);
  if (keys.has(sec)) return sec;
  // Sub-sections such as Pokémon/Trainer/Energy belong to the `main` rule section.
  if (Array.isArray(format.subSections) && format.subSections.some((s) => s.key === sec)) {
    return 'main';
  }
  if (sec === 'bench' || sec === 'maybe' || sec === 'maybeboard') return 'bench';
  if (sec === 'sideboard' && keys.has('side')) return 'side';
  return sec || 'main';
}

function matchesUnlimited(card, rule) {
  if (!rule) return false;
  if (rule === 'basic_energy') return isBasicEnergy(card);
  if (rule === 'any_number') return hasAnyNumberText(card);
  if (rule === 'basic_land_or_any_number') return isBasicLand(card) || hasAnyNumberText(card);
  return false;
}

function matchesGroup(card, match) {
  switch (match) {
    case 'ace_spec':
      return isAceSpec(card);
    case 'radiant':
      return isRadiant(card);
    case 'signature':
      return hasTag(card, 'signature') || cardStats(card).signature === true;
    case 'super_combo':
      return isSuperCombo(card);
    case 'ultimate':
      return isUltimate(card);
    case 'dragon_ball':
      return isDragonBall(card);
    case 'special_trigger': {
      const t = norm(cardStats(card).trigger);
      return t === 'special' || hasTag(card, 'special trigger') || hasTag(card, 'special_trigger');
    }
    case 'color_trigger': {
      const t = norm(cardStats(card).trigger);
      return t === 'color' || t === 'colour' || hasTag(card, 'color trigger') || hasTag(card, 'color_trigger');
    }
    case 'final_trigger': {
      const t = norm(cardStats(card).trigger);
      return t === 'final' || hasTag(card, 'final trigger') || hasTag(card, 'final_trigger');
    }
    case 'trigger':
      return isTriggerCard(card);
    case 'heal':
      return norm(cardStats(card).trigger) === 'heal' || hasTag(card, 'heal');
    case 'over':
      return norm(cardStats(card).trigger) === 'over' || hasTag(card, 'over') || hasTag(card, 'over trigger');
    case 'sentinel':
      return cardStats(card).sentinel === true || hasTag(card, 'sentinel');
    case 'climax':
      return cardKind(card) === 'climax' || hasTag(card, 'climax');
    default:
      return false;
  }
}

function formatSectionText(section, count) {
  if (section.min === section.max) {
    if (count < section.min) {
      const need = section.min - count;
      if (section.key === 'leader' || section.key === 'hero' || section.key === 'legend' || section.key === 'avatar' || section.key === 'base') {
        return need === 1 ? `Pick a ${section.label.toLowerCase().replace(/s$/, '')}` : `Pick ${need} ${section.label.toLowerCase()}`;
      }
      return `${need} ${need === 1 ? 'card' : 'cards'} to go in ${section.label}`;
    }
    const extra = count - section.max;
    return `${extra} over in ${section.label} (${section.max} allowed)`;
  }
  if (count < section.min) {
    const need = section.min - count;
    return `${need} more in ${section.label} (min ${section.min})`;
  }
  if (section.max !== null && count > section.max) {
    const extra = count - section.max;
    return `${extra} over in ${section.label} (max ${section.max})`;
  }
  return '';
}

function checkIdentity(format, entries, bySection, issues) {
  const idRule = format.identity;
  if (!idRule) return;
  const checkSections = idRule.sections || ['main'];
  const checkEntries = entries.filter((e) => checkSections.includes(e.section));

  if (idRule.type === 'leader_colors') {
    const leaders = bySection.get(idRule.leaderSection) || [];
    if (!leaders.length) return;
    const allowed = new Set();
    for (const l of leaders) {
      for (const c of cardColours(l.card)) allowed.add(norm(c));
    }
    if (!allowed.size) return;
    const bad = [];
    for (const e of checkEntries) {
      const cols = cardColours(e.card);
      if (cols.some((c) => !isNeutralColour(c) && !allowed.has(norm(c)))) bad.push(e);
    }
    if (bad.length) {
      const keys = [...new Set(bad.map((e) => e.item.key))];
      const names = [...new Set(bad.map((e) => e.item.name || e.card?.name || e.item.key))];
      issues.push({
        level: idRule.level || 'error',
        code: 'off_colour',
        text: `${names.slice(0, 2).join(', ')} outside ${idRule.leaderSection} colours`,
        keys,
      });
    }
    return;
  }

  if (idRule.type === 'max_colors') {
    const seen = new Set();
    const offenders = [];
    for (const e of checkEntries) {
      for (const c of cardColours(e.card)) {
        if (!isNeutralColour(c)) seen.add(norm(c));
      }
    }
    if (seen.size > idRule.max) {
      const label = idRule.label || 'colours';
      for (const e of checkEntries) {
        if (cardColours(e.card).some((c) => !isNeutralColour(c))) offenders.push(e.item.key);
      }
      issues.push({
        level: idRule.level || 'error',
        code: 'too_many_colors',
        text: `${seen.size} ${label} used, ${idRule.max} allowed`,
        keys: [...new Set(offenders)],
      });
    }
    return;
  }

  if (idRule.type === 'sw_aspects') {
    const leaders = (idRule.leaderSections || ['leader', 'base'])
      .flatMap((sec) => bySection.get(sec) || []);
    if (!leaders.length) return;
    const allowed = new Set();
    for (const l of leaders) {
      for (const c of cardColours(l.card)) allowed.add(norm(c));
    }
    if (!allowed.size) return;
    const bad = [];
    for (const e of checkEntries) {
      const cols = cardColours(e.card);
      if (cols.some((c) => !isNeutralColour(c) && !allowed.has(norm(c)))) bad.push(e);
    }
    if (bad.length) {
      issues.push({
        level: 'note',
        code: 'off_aspect',
        text: `${bad.length} off-aspect ${bad.length === 1 ? 'card' : 'cards'} costs more`,
        keys: [...new Set(bad.map((e) => e.item.key))],
      });
    }
    return;
  }

  if (idRule.type === 'hero_class') {
    const heroes = bySection.get(idRule.leaderSection) || [];
    if (!heroes.length) return;
    const allowed = new Set(['generic']);
    for (const h of heroes) {
      for (const c of cardClasses(h.card)) allowed.add(c);
    }
    if (allowed.size <= 1) return;
    const bad = [];
    for (const e of checkEntries) {
      const classes = cardClasses(e.card);
      if (classes.length && classes.some((c) => !allowed.has(c))) bad.push(e);
    }
    if (bad.length) {
      issues.push({
        level: idRule.level || 'note',
        code: 'off_class',
        text: `${bad.length} ${bad.length === 1 ? 'card' : 'cards'} outside hero class`,
        keys: [...new Set(bad.map((e) => e.item.key))],
      });
    }
    return;
  }

  if (idRule.type === 'leader_class_or_neutral') {
    const leaders = bySection.get(idRule.leaderSection) || [];
    if (!leaders.length) return;
    const allowed = new Set(['neutral']);
    for (const l of leaders) {
      for (const c of cardClasses(l.card)) allowed.add(c);
    }
    if (allowed.size <= 1) return;
    const bad = [];
    for (const e of checkEntries) {
      const classes = cardClasses(e.card);
      if (classes.length && classes.some((c) => !allowed.has(c))) bad.push(e);
    }
    if (bad.length) {
      issues.push({
        level: idRule.level || 'error',
        code: 'off_class',
        text: `${bad.length} ${bad.length === 1 ? 'card' : 'cards'} outside leader class`,
        keys: [...new Set(bad.map((e) => e.item.key))],
      });
    }
    return;
  }

  if (idRule.type === 'single_title') {
    const titles = new Map();
    for (const e of checkEntries) {
      const t = cardTitleCode(e.card);
      if (!t) continue;
      if (!titles.has(t)) titles.set(t, []);
      titles.get(t).push(e.item.key);
    }
    if (titles.size > 1) {
      const allKeys = [];
      for (const list of titles.values()) allKeys.push(...list);
      issues.push({
        level: idRule.level || 'error',
        code: 'mixed_titles',
        text: `${titles.size} titles mixed, 1 allowed`,
        keys: [...new Set(allKeys)],
      });
    }
    return;
  }

  if (idRule.type === 'single_nation') {
    const nations = new Map();
    for (const e of checkEntries) {
      const n = cardNation(e.card);
      if (!n) continue;
      if (!nations.has(n)) nations.set(n, []);
      nations.get(n).push(e.item.key);
    }
    if (nations.size > 1) {
      const allKeys = [];
      for (const list of nations.values()) allKeys.push(...list);
      issues.push({
        level: idRule.level || 'note',
        code: 'mixed_nations',
        text: `${nations.size} nations mixed`,
        keys: [...new Set(allKeys)],
      });
    }
  }
}

/**
 * Check a deck against its game/format rules.
 * Returns `[{ level: 'error'|'note', code, text, keys }]`.
 */
export function checkDeck(deck, index) {
  const gameId = norm(deck?.game);
  const rules = getGameRules(gameId);
  const format = getFormatRules(gameId, deck?.format);
  const issues = [];

  if (rules.unruled || format.unruled) {
    issues.push({
      level: 'note',
      code: 'no_rules',
      text: 'No rule check for this game yet',
      keys: [],
    });
    return issues;
  }

  const sizeLevel = format.confirmed === false ? 'note' : 'error';
  const items = Array.isArray(deck?.items) ? deck.items : [];
  const entries = [];
  const bySection = new Map();
  const sectionCounts = new Map();

  for (const sec of format.sections) {
    bySection.set(sec.key, []);
    sectionCounts.set(sec.key, 0);
  }

  for (const item of items) {
    const qty = Math.max(0, Math.trunc(Number(item?.qty) || 0));
    if (qty <= 0) continue;
    const sec = effectiveSection(item, format);
    if (sec === 'bench') continue;
    const card = lookupCard(item, index);
    const entry = { item, card, qty, section: sec };
    entries.push(entry);
    if (!bySection.has(sec)) bySection.set(sec, []);
    bySection.get(sec).push(entry);
    sectionCounts.set(sec, (sectionCounts.get(sec) || 0) + qty);
  }

  // Token guard (e.g. Gundam EX Base / EX Resource).
  if (format.disallowTokens) {
    const tokens = entries.filter((e) => isTokenCard(e.card));
    if (tokens.length) {
      issues.push({
        level: 'error',
        code: 'token_not_allowed',
        text: 'Tokens are not deck cards',
        keys: [...new Set(tokens.map((e) => e.item.key))],
      });
    }
  }

  // Section sizes & unique names.
  for (const sec of format.sections) {
    const count = sectionCounts.get(sec.key) || 0;
    const underMin = count < sec.min;
    const overMax = sec.max !== null && count > sec.max;
    if (underMin || overMax) {
      issues.push({
        level: sizeLevel,
        code: underMin ? `section_min_${sec.key}` : `section_max_${sec.key}`,
        text: formatSectionText(sec, count),
        keys: (bySection.get(sec.key) || []).map((e) => e.item.key),
      });
    }
    if (sec.uniqueNames) {
      const seen = new Map();
      for (const e of bySection.get(sec.key) || []) {
        const nm = norm(e.card?.name ?? e.item.name ?? e.item.key);
        const cur = seen.get(nm) || { qty: 0, name: e.card?.name ?? e.item.name ?? e.item.key, keys: [] };
        cur.qty += e.qty;
        cur.keys.push(e.item.key);
        seen.set(nm, cur);
      }
      for (const info of seen.values()) {
        if (info.qty > 1) {
          issues.push({
            level: sizeLevel,
            code: `unique_names_${sec.key}`,
            text: `${info.name} repeated in ${sec.label}`,
            keys: [...new Set(info.keys)],
          });
        }
      }
    }
  }

  // Combined section totals (e.g. Riftbound main+champion 40, Commander 100).
  if (Array.isArray(format.combined)) {
    for (const combo of format.combined) {
      const total = combo.keys.reduce((sum, k) => sum + (sectionCounts.get(k) || 0), 0);
      if (total < combo.min) {
        const need = combo.min - total;
        issues.push({
          level: sizeLevel,
          code: 'combined_min',
          text: `${need} ${need === 1 ? 'card' : 'cards'} to go in ${combo.label}`,
          keys: [],
        });
      } else if (combo.max !== null && total > combo.max) {
        const extra = total - combo.max;
        issues.push({
          level: sizeLevel,
          code: 'combined_max',
          text: `${extra} over in ${combo.label} (${combo.max} allowed)`,
          keys: [],
        });
      }
    }
  }

  // Copy limits.
  const copyRule = format.copies;
  if (copyRule && (copyRule.max !== null || copyRule.byRarity)) {
    const scope = copyRule.scope || format.sections.map((s) => s.key);
    const groups = new Map();
    for (const e of entries) {
      if (!scope.includes(e.section)) continue;
      if (matchesUnlimited(e.card, format.unlimitedIf)) continue;
      const key = ruleCopyKey(e.card, copyRule.by);
      const secOverride = copyRule.bySection?.[e.section];
      const maxAllowed = secOverride !== undefined
        ? secOverride
        : (copyRule.byRarity ? rarityCap(e.card, copyRule.byRarity) : copyRule.max);
      if (maxAllowed === null || maxAllowed === undefined) continue;
      const bucket = copyRule.perSection || secOverride !== undefined ? `${e.section}::${key}` : key;
      const cur = groups.get(bucket) || {
        qty: 0,
        max: maxAllowed,
        name: e.card?.name ?? e.item.name ?? e.item.key,
        keys: [],
      };
      cur.qty += e.qty;
      cur.max = Math.min(cur.max, maxAllowed);
      cur.keys.push(e.item.key);
      groups.set(bucket, cur);
    }
    for (const info of groups.values()) {
      if (info.qty > info.max) {
        issues.push({
          level: 'error',
          code: 'copy_limit',
          text: `${info.qty} × ${info.name}, ${info.max} allowed`,
          keys: [...new Set(info.keys)],
        });
      }
    }
  }

  // Group caps (ACE SPEC, Radiant, Signature, Super Combo, triggers, Climax, etc.).
  if (Array.isArray(format.groupCaps)) {
    const playableKeys = new Set(format.sections.map((s) => s.key));
    for (const cap of format.groupCaps) {
      let total = 0;
      const keys = [];
      for (const e of entries) {
        if (!playableKeys.has(e.section)) continue;
        if (matchesGroup(e.card, cap.match)) {
          total += e.qty;
          keys.push(e.item.key);
        }
      }
      if (total > cap.max) {
        issues.push({
          level: cap.level || 'error',
          code: cap.code,
          text: `${total} ${cap.label}, ${cap.max} allowed`,
          keys: [...new Set(keys)],
        });
      }
    }
  }

  // Pokémon Basic check.
  if (format.requireBasicPokemon) {
    const mainEntries = bySection.get('main') || [];
    if (!mainEntries.some((e) => isBasicPokemon(e.card))) {
      issues.push({
        level: 'error',
        code: 'missing_basic',
        text: 'Add at least 1 Basic Pokémon',
        keys: [],
      });
    }
  }

  // Rarity restriction (e.g. Flesh and Blood Silver Age: common and rare only, note).
  if (format.rarityOnly) {
    const allowed = new Set(format.rarityOnly.allowed.map(norm));
    const bad = [];
    for (const e of bySection.get('main') || []) {
      const r = norm(cardStats(e.card).rarity ?? e.card?.rarity);
      if (r && !allowed.has(r)) bad.push(e.item.key);
    }
    if (bad.length) {
      issues.push({
        level: format.rarityOnly.level || 'note',
        code: 'rarity_restricted',
        text: `${bad.length} ${bad.length === 1 ? 'card' : 'cards'} not ${format.rarityOnly.label}`,
        keys: [...new Set(bad)],
      });
    }
  }

  // Identity checks (colours, aspects, class, title, nation).
  checkIdentity(format, entries, bySection, issues);

  return issues;
}

/**
 * One short sentence summarizing what to do next for a deck.
 * Examples: "Pick a leader", "8 cards to go", "Ready".
 */
export function nextStep(deck, index) {
  const gameId = norm(deck?.game);
  const rules = getGameRules(gameId);
  const format = getFormatRules(gameId, deck?.format);
  if (rules.unruled || format.unruled) return 'Ready';

  const issues = checkDeck(deck, index);
  const sectionCounts = new Map();
  for (const sec of format.sections) sectionCounts.set(sec.key, 0);
  for (const item of Array.isArray(deck?.items) ? deck.items : []) {
    const qty = Math.max(0, Math.trunc(Number(item?.qty) || 0));
    if (!qty) continue;
    const sec = effectiveSection(item, format);
    if (sec === 'bench') continue;
    sectionCounts.set(sec, (sectionCounts.get(sec) || 0) + qty);
  }

  // 1. Missing required single-slot centerpiece (leader/hero/legend/avatar/base/commander).
  const leadOrder = ['leader', 'legend', 'hero', 'avatar', 'commander', 'base'];
  for (const key of leadOrder) {
    const sec = format.sections.find((s) => s.key === key);
    if (!sec) continue;
    const count = sectionCounts.get(key) || 0;
    if (count < sec.min) {
      const noun = sec.label.toLowerCase().replace(/s$/, '');
      if (sec.min - count === 1) return `Pick a ${noun}`;
      return `Pick ${sec.min - count} ${sec.label.toLowerCase()}`;
    }
  }

  // 2. Remaining cards needed in primary sections.
  for (const sec of format.sections) {
    const count = sectionCounts.get(sec.key) || 0;
    if (count < sec.min) {
      const need = sec.min - count;
      return `${need} ${need === 1 ? 'card' : 'cards'} to go`;
    }
  }

  // 3. Combined min (e.g. Commander 100).
  if (Array.isArray(format.combined)) {
    for (const combo of format.combined) {
      const total = combo.keys.reduce((sum, k) => sum + (sectionCounts.get(k) || 0), 0);
      if (total < combo.min) {
        const need = combo.min - total;
        return `${need} ${need === 1 ? 'card' : 'cards'} to go`;
      }
    }
  }

  // 4. First error issue.
  const firstError = issues.find((i) => i.level === 'error');
  if (firstError) return firstError.text;

  // 5. Over/under notes on unconfirmed formats still get reported concisely.
  const firstSizeNote = issues.find((i) => i.code.startsWith('section_') || i.code.startsWith('combined_'));
  if (firstSizeNote) return firstSizeNote.text;

  return 'Ready';
}
