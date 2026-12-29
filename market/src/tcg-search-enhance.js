/**
 * Community-aware search intelligence for all 54 TCGs on Pokoin.
 *
 * Pure, framework-free module shared by SearchBox.jsx, Search.jsx, and
 * LandingSearch.jsx. Every alias, set-code rewrite, card-code normalizer,
 * placeholder, and discovery chip is strictly scoped to its game id so
 * cross-TCG shorthands never collide (e.g. SP = Signed/Special in Weiss
 * Schwarz / One Piece, never Pokémon condition; CNC = Command and Conquer in
 * Flesh and Blood only).
 */

const RECENT_STORAGE_KEY = 'pokoin.search.recent.v1';
const MAX_RECENT = 5;
const MAX_RECENT_CHARS = 80;

/**
 * Helper to create a compact, consistent card-code normalizer that turns
 * spaced or single-digit set prefixes (`op5 119`, `op05 119`, `op5-119`) into
 * canonical catalog codes (`OP05-119`).
 */
function makeHyphenCodeNormalizer(prefixes, { padSet = 2, padNum = 0, upperPrefix = true } = {}) {
  const alt = prefixes.join('|');
  const pairRe = new RegExp(`\\b(${alt})(\\d{1,2})[\\s\\-\\/]+(\\d{1,4}[a-z]?)\\b`, 'gi');
  const setOnlyRe = padSet > 1
    ? new RegExp(`\\b(${alt})(\\d)(?!\\d)\\b`, 'gi')
    : null;
  return (text, matches) => {
    let out = text.replace(pairRe, (full, pfx, setNum, cardNum) => {
      const p = upperPrefix ? pfx.toUpperCase() : pfx;
      const s = padSet > 1 ? setNum.padStart(padSet, '0') : setNum;
      const numMatch = /^(\d+)([a-z]?)$/i.exec(cardNum);
      const n = numMatch && padNum > 1
        ? `${numMatch[1].padStart(padNum, '0')}${numMatch[2]}`
        : cardNum.toUpperCase();
      const canonical = `${p}${s}-${n}`;
      if (canonical.toLowerCase() !== full.toLowerCase()) {
        matches.push({ from: full, to: canonical });
      }
      return canonical;
    });
    if (setOnlyRe) {
      out = out.replace(setOnlyRe, (full, pfx, setNum) => {
        const p = upperPrefix ? pfx.toUpperCase() : pfx;
        const canonical = `${p}${setNum.padStart(padSet, '0')}`;
        if (canonical.toLowerCase() !== full.toLowerCase()) {
          matches.push({ from: full, to: canonical });
        }
        return canonical;
      });
    }
    return out;
  };
}

/** Alpha-prefix + 3-digit collector number: `ogn 303` → `OGN-303` or `wtr 001` → `WTR001`. */
function makeAlphaCodeNormalizer(prefixes, { separator = '-', padNum = 3 } = {}) {
  const alt = prefixes.join('|');
  const re = new RegExp(`\\b(${alt})[\\s\\-]+(\\d{1,3}[a-z]?)\\b`, 'gi');
  return (text, matches) => text.replace(re, (full, pfx, cardNum) => {
    const numMatch = /^(\d+)([a-z]?)$/i.exec(cardNum);
    const n = numMatch && padNum > 1
      ? `${numMatch[1].padStart(padNum, '0')}${numMatch[2]}`
      : cardNum.toUpperCase();
    const canonical = `${pfx.toUpperCase()}${separator}${n}`;
    if (canonical.toLowerCase() !== full.toLowerCase()) {
      matches.push({ from: full, to: canonical });
    }
    return canonical;
  });
}

const ONE_PIECE_CODE = makeHyphenCodeNormalizer(['op', 'st', 'eb', 'prb'], { padSet: 2, padNum: 3 });
const DIGIMON_CODE = makeHyphenCodeNormalizer(['bt', 'ex', 'st', 'rb'], { padSet: 1, padNum: 3 });
const DBS_CODE = makeHyphenCodeNormalizer(['fb', 'fs', 'bt', 'sb'], { padSet: 2, padNum: 3 });
const GUNDAM_CODE = makeHyphenCodeNormalizer(['gd', 'st', 'eb'], { padSet: 2, padNum: 3 });
const SHADOWVERSE_CODE = makeHyphenCodeNormalizer(['bp', 'sd', 'cp', 'csd'], { padSet: 2, padNum: 3 });
const BSS_CODE = makeHyphenCodeNormalizer(['bss', 'sd'], { padSet: 2, padNum: 3 });
const RIFTBOUND_CODE = makeAlphaCodeNormalizer(['ogn', 'sfd', 'unl', 'ven'], { separator: '-', padNum: 3 });
const YUGIOH_CODE = makeAlphaCodeNormalizer(['lob', 'mrd', 'mrl', 'psv', 'lon', 'lod', 'pgd', 'mfc', 'dcr', 'ioc', 'ast', 'ra01', 'ra02', 'ra03', 'ra04'], { separator: '-', padNum: 3 });
const FAB_CODE = makeAlphaCodeNormalizer(['wtr', 'arc', 'cru', 'mon', 'ele', 'evr', 'upr', 'dyn', 'out', 'dtd', 'evo', 'hvy', 'mst', 'ros', 'hnt'], { separator: '', padNum: 3 });

function hololiveCodeNormalizer(text, matches) {
  return text.replace(/\b(hbp|hsd)(\d{1,2})[\s\-]+(\d{1,3})\b/gi, (full, pfx, setNum, cardNum) => {
    const p = pfx.toLowerCase() === 'hbp' ? 'hBP' : 'hSD';
    const canonical = `${p}${setNum.padStart(2, '0')}-${cardNum.padStart(3, '0')}`;
    if (canonical.toLowerCase() !== full.toLowerCase()) {
      matches.push({ from: full, to: canonical });
    }
    return canonical;
  });
}

function finalFantasyCodeNormalizer(text, matches) {
  return text.replace(/\b(\d{1,2})\s+(\d{3}[chlrs]?)\b/gi, (full, opus, cardNum) => {
    const canonical = `${opus}-${cardNum.toUpperCase()}`;
    matches.push({ from: full, to: canonical });
    return canonical;
  });
}

function vanguardCodeNormalizer(text, matches) {
  return text.replace(/\b(dz|d|v|g)\s+(bt|td|eb|ss)(\d{1,2})\b/gi, (full, era, kind, num) => {
    const canonical = `${era.toUpperCase()}-${kind.toUpperCase()}${num.padStart(2, '0')}`;
    matches.push({ from: full, to: canonical });
    return canonical;
  });
}

/**
 * Community profiles for every supported TCG in market/src/game.js (all 54).
 *
 * - `placeholder`: game-authentic input placeholder
 * - `tip`: compact community syntax hint shown in the empty-focus panel
 * - `chips`: 4-5 curated popular community searches
 * - `phrases`: multi-word slang/nickname rewrites (matched case-insensitively on word boundaries)
 * - `terms`: 3+ char unambiguous single-token aliases (safe standalone or multi-token)
 * - `pairedTerms`: 2-char abbreviations (expanded ONLY when query has >= 2 tokens)
 * - `normalizeCode`: optional card-code normalizer function
 */
export const TCG_SEARCH_PROFILES = Object.freeze({
  pokemon: {
    placeholder: 'Search Pokémon: Charizard 151, Umbreon SIR, 199/165…',
    tip: 'Try collector numbers (199/165), rarities (SIR, FA, AA, TG), artists, or nicknames (Moonbreon, Zard).',
    chips: ['Charizard 151', 'Umbreon VMAX', 'Pikachu Illustration', 'Gengar', 'Prismatic Evolutions'],
    phrases: {
      'bubble mew': 'Mew ex 232',
      'evo skies': 'Evolving Skies',
      'alt art': 'Illustration',
    },
    terms: {
      moonbreon: 'Umbreon VMAX 215',
      chonkachu: 'Pikachu VMAX',
      zard: 'Charizard',
      evoskies: 'Evolving Skies',
    },
    pairedTerms: {},
  },

  one_piece: {
    placeholder: 'Search One Piece: Luffy Manga, OP05-119, Nami AA…',
    tip: 'Try card codes (OP05-119, ST01-001), Manga, AA (Alternate Art), G5, or Doffy.',
    chips: ['Monkey.D.Luffy', 'OP05-119', 'Luffy Manga', 'Nami Alternate Art', 'Shanks'],
    phrases: {
      'gear 5': 'Monkey.D.Luffy',
      'gear five': 'Monkey.D.Luffy',
      'alt art': 'Alternate Art',
    },
    terms: {
      komipara: 'Manga',
      altart: 'Alternate Art',
      alt: 'Alternate Art',
      sec: 'Secret Rare',
      doffy: 'Donquixote Doflamingo',
      prb1: 'PRB01',
    },
    pairedTerms: {
      aa: 'Alternate Art',
      g5: 'Monkey.D.Luffy',
      wb: 'Edward.Newgate',
      bb: 'Marshall.D.Teach',
    },
    normalizeCode: ONE_PIECE_CODE,
  },

  riftbound: {
    placeholder: 'Search Riftbound: Ahri Overnumbered, Jinx, OGN…',
    tip: 'Try set codes (OGN, SFD, UNL, VEN), Overnumbered, Showcase, AA, or champion names.',
    chips: ['Ahri', 'Jinx', 'Overnumbered', 'OGN', 'Yasuo'],
    phrases: {
      'alt art': 'Alternate Art',
      'lee sin': 'Lee Sin',
    },
    terms: {
      sfd: 'Spiritforged',
      unl: 'Unleashed',
      ven: 'Vendetta',
      kaisa: "Kai'Sa",
      leesin: 'Lee Sin',
      altart: 'Alternate Art',
      sig: 'Signature',
      champ: 'Champion',
    },
    pairedTerms: {
      aa: 'Alternate Art',
      on: 'Overnumbered',
      mf: 'Miss Fortune',
      tf: 'Twisted Fate',
    },
    normalizeCode: RIFTBOUND_CODE,
  },

  magic: {
    placeholder: 'Search Magic: Rhystic Study, MH3, Borderless, Bob…',
    tip: 'Try set codes (MH3, LTR, CMM, SLD), variants (Borderless, EA), or nicknames (Bob, Gary, Goyf).',
    chips: ['Rhystic Study', 'Sheoldred', 'Modern Horizons 3', 'Dark Confidant', 'Borderless'],
    phrases: {
      'sad robot': 'Solemn Simulacrum',
      'extended art': 'Extended Art',
    },
    terms: {
      mh3: 'Modern Horizons 3',
      mh2: 'Modern Horizons 2',
      mh1: 'Modern Horizons',
      cmm: 'Commander Masters',
      ltr: 'Lord of the Rings',
      blb: 'Bloomburrow',
      dsk: 'Duskmourn',
      fdn: 'Foundations',
      dft: 'Aetherdrift',
      tdm: 'Tarkir',
      fin: 'Final Fantasy',
      sld: 'Secret Lair',
      lci: 'Lost Caverns of Ixalan',
      otj: 'Outlaws of Thunder Junction',
      woe: 'Wilds of Eldraine',
      mom: 'March of the Machine',
      neo: 'Kamigawa',
      bob: 'Dark Confidant',
      gary: 'Gray Merchant of Asphodel',
      steve: 'Sakura-Tribe Elder',
      skittles: 'Skithiryx',
      goyf: 'Tarmogoyf',
      snap: 'Snapcaster Mage',
      fow: 'Force of Will',
      rhystic: 'Rhystic Study',
      bolas: 'Nicol Bolas',
      edh: 'Commander',
      cmd: 'Commander',
    },
    pairedTerms: {
      ea: 'Extended Art',
      bl: 'Borderless',
    },
  },

  yugioh: {
    placeholder: 'Search Yu-Gi-Oh!: Blue-Eyes, Ash Blossom, QCR, Starlight…',
    tip: 'Try rarities (QCR, Starlight, Ultimate) or staples (BEWD, Ash, Imperm, Droll, Nib).',
    chips: ['Blue-Eyes White Dragon', 'Ash Blossom', 'Dark Magician', 'Quarter Century', 'Starlight'],
    phrases: {
      'blue eyes': 'Blue-Eyes White Dragon',
      'red eyes': 'Red-Eyes Black Dragon',
    },
    terms: {
      qcr: 'Quarter Century',
      qcsr: 'Quarter Century',
      slr: 'Starlight',
      utr: 'Ultimate Rare',
      ulti: 'Ultimate Rare',
      scr: 'Secret Rare',
      psr: 'Prismatic Secret',
      plat: 'Platinum Secret',
      bewd: 'Blue-Eyes White Dragon',
      rebd: 'Red-Eyes Black Dragon',
      dmg: 'Dark Magician Girl',
      ash: 'Ash Blossom',
      imperm: 'Infinite Impermanence',
      droll: 'Droll & Lock Bird',
      nib: 'Nibiru',
      ttt: 'Triple Tactics Talent',
      veiler: 'Effect Veiler',
      baronne: 'Baronne de Fleur',
      zeus: 'Divine Arsenal AA-ZEUS',
    },
    pairedTerms: {
      dm: 'Dark Magician',
      cr: "Collector's Rare",
      gr: 'Ghost Rare',
      ur: 'Ultra Rare',
      sr: 'Super Rare',
    },
    normalizeCode: YUGIOH_CODE,
  },

  lorcana: {
    placeholder: 'Search Lorcana: Elsa Enchanted, TFC, Stitch…',
    tip: 'Try set codes (TFC, ROTF, ITI, URS), Enchanted (Ench), or AWNW.',
    chips: ['Elsa Enchanted', 'The First Chapter', 'Stitch', 'Ariel', 'Mickey Mouse'],
    phrases: {
      'first chapter': 'The First Chapter',
    },
    terms: {
      tfc: 'The First Chapter',
      rotf: 'Rise of the Floodborn',
      iti: 'Into the Inklands',
      urs: "Ursula's Return",
      azs: 'Azurite Sea',
      ench: 'Enchanted',
      leg: 'Legendary',
      awnw: 'A Whole New World',
    },
    pairedTerms: {
      cf: 'Cold Foil',
      ss: 'Shimmering Skies',
    },
  },

  flesh_and_blood: {
    placeholder: 'Search Flesh and Blood: Command and Conquer, Tunic, WTR…',
    tip: 'Try staples (CNC, Tunic, E-Strike), set codes (WTR, HVY, MST), or CF / RF / Marvel.',
    chips: ['Command and Conquer', 'Fyendal', 'Cold Foil', 'Welcome to Rathe', 'Marvel'],
    phrases: {
      'e strike': 'Enlightened Strike',
      'cold foil': 'Cold Foil',
    },
    terms: {
      cnc: 'Command and Conquer',
      estrike: 'Enlightened Strike',
      tunic: "Fyendal's Spring Tunic",
      aow: 'Art of War',
      wtr: 'Welcome to Rathe',
      arc: 'Arcane Rising',
      cru: 'Crucible of War',
      mon: 'Monarch',
      ele: 'Tales of Aria',
      evr: 'Everfest',
      upr: 'Uprising',
      dyn: 'Dynasty',
      out: 'Outsiders',
      dtd: 'Dusk till Dawn',
      evo: 'Bright Lights',
      hvy: 'Heavy Hitters',
      mst: 'Part the Mistveil',
      ros: 'Rosetta',
      hnt: 'The Hunted',
    },
    pairedTerms: {
      cf: 'Cold Foil',
      rf: 'Rainbow Foil',
      ea: 'Extended Art',
    },
    normalizeCode: FAB_CODE,
  },

  digimon: {
    placeholder: 'Search Digimon: Omnimon, BT1-084, Beelzemon AA…',
    tip: 'Try card codes (BT1-084, EX1-001), AA (Alternate Art), or names (Omni, WarGrey, Beelze).',
    chips: ['Omnimon', 'BT1-084', 'Beelzemon', 'Alternate Art', 'WarGreymon'],
    phrases: {
      'alt art': 'Alternate Art',
    },
    terms: {
      omni: 'Omnimon',
      wargrey: 'WarGreymon',
      beelze: 'Beelzemon',
      imperial: 'Imperialdramon',
      dukemon: 'Gallantmon',
      altart: 'Alternate Art',
      sec: 'Secret Rare',
    },
    pairedTerms: {
      aa: 'Alternate Art',
    },
    normalizeCode: DIGIMON_CODE,
  },

  dragon_ball_super: {
    placeholder: 'Search Dragon Ball Super: Goku, FB01, God Rare…',
    tip: 'Try Fusion World codes (FB01-001, FS01), GDR (God Rare), SPR, or UI Goku.',
    chips: ['Son Goku', 'God Rare', 'FB01', 'Vegeta', 'Broly'],
    phrases: {
      'ui goku': 'Ultra Instinct Goku',
      'alt art': 'Alternate Art',
    },
    terms: {
      gdr: 'God Rare',
      spr: 'Special Rare',
      altart: 'Alternate Art',
    },
    pairedTerms: {
      aa: 'Alternate Art',
    },
    normalizeCode: DBS_CODE,
  },

  vanguard: {
    placeholder: 'Search Vanguard: Dragonic Overlord, Blaster Blade, FFR…',
    tip: 'Try set codes (DZ-BT01, D-BT01), FFR, DSR, LSR, or Over Trigger (OVR).',
    chips: ['Dragonic Overlord', 'Blaster Blade', 'FFR', 'Over Trigger', 'Chronojet'],
    phrases: {},
    terms: {
      ovr: 'Over Trigger',
      dsr: 'Dress Secret',
      lsr: 'Lyrical Secret',
      overlord: 'Dragonic Overlord',
    },
    pairedTerms: {
      ot: 'Over Trigger',
    },
    normalizeCode: vanguardCodeNormalizer,
  },

  star_wars: {
    placeholder: 'Search Star Wars Unlimited: Darth Vader Showcase, SOR, Boba…',
    tip: 'Try set codes (SOR, SHD, TWI, JTL, LOF), Showcase (SC), Hyperspace (HS), or Vader/Boba.',
    chips: ['Darth Vader', 'Boba Fett', 'Showcase', 'Hyperspace', 'Spark of Rebellion'],
    phrases: {},
    terms: {
      sor: 'Spark of Rebellion',
      shd: 'Shadows of the Galaxy',
      twi: 'Twilight of the Republic',
      jtl: 'Jump to Lightspeed',
      lof: 'Legends of the Force',
      vader: 'Darth Vader',
      boba: 'Boba Fett',
      palp: 'Emperor Palpatine',
      mando: 'Mandalorian',
      hsf: 'Hyperspace Foil',
    },
    pairedTerms: {
      sc: 'Showcase',
      hs: 'Hyperspace',
    },
  },

  union_arena: {
    placeholder: 'Search Union Arena: Nezuko, JJK, Demon Slayer, Action Point…',
    tip: 'Try series shortcuts (JJK, HxH, KNY, MHA, OPM, SAO, FMA), Action Point (AP), or AA.',
    chips: ['Nezuko Kamado', 'Jujutsu Kaisen', 'Demon Slayer', 'Action Point', 'Satoru Gojo'],
    phrases: {
      'alt art': 'Alternate Art',
    },
    terms: {
      jjk: 'Jujutsu Kaisen',
      hxh: 'Hunter x Hunter',
      kny: 'Demon Slayer',
      mha: 'My Hero Academia',
      opm: 'One Punch Man',
      sao: 'Sword Art Online',
      fma: 'Fullmetal Alchemist',
      cgh: 'Code Geass',
      altart: 'Alternate Art',
      gojo: 'Satoru Gojo',
      sukuna: 'Ryomen Sukuna',
      tanjiro: 'Tanjiro Kamado',
      nezuko: 'Nezuko Kamado',
    },
    pairedTerms: {
      aa: 'Alternate Art',
      ap: 'Action Point',
    },
  },

  gundam: {
    placeholder: 'Search Gundam: Wing Zero, Gundam, Char, EB-01…',
    tip: 'Try mobile suit names (Wing Zero, Exia, Freedom, RX-78), set codes (GD01, EB01), or LR.',
    chips: ['Wing Zero', 'Gundam', 'Char', 'Freedom', 'EB-01'],
    phrases: {
      'alt art': 'Alternate Art',
    },
    terms: {
      rx78: 'Gundam',
      'rx-78': 'Gundam',
      altart: 'Alternate Art',
    },
    pairedTerms: {
      aa: 'Alternate Art',
    },
    normalizeCode: GUNDAM_CODE,
  },

  sorcery: {
    placeholder: "Search Sorcery: Philosopher's Stone, Curio, Avatar, Arthurian…",
    tip: 'Try Curio, Unique, Avatar, Beta, Alpha, or AL (Arthurian Legends).',
    chips: ["Philosopher's Stone", 'Curio', 'Avatar', 'Arthurian Legends', 'Beta'],
    phrases: {},
    terms: {
      curiosa: 'Curio',
    },
    pairedTerms: {
      al: 'Arthurian Legends',
      ps: "Philosopher's Stone",
    },
  },

  palworld: {
    placeholder: 'Search Palworld TCG: Cattiva, Lamball, Chillet, Jetragon…',
    tip: 'Search by Pal name, element, or set.',
    chips: ['Chillet', 'Depresso', 'Jetragon', 'Anubis', 'Grizzbolt'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  cyberpunk: {
    placeholder: 'Search Cyberpunk TCG: Lucy, David, Johnny Silverhand…',
    tip: 'Search by Edgerunner, Night City character, or rarity.',
    chips: ['Lucy', 'David', 'Johnny Silverhand', 'Rebecca', 'Adam Smasher'],
    phrases: {},
    terms: {
      silverhand: 'Johnny Silverhand',
    },
    pairedTerms: {},
  },

  weiss_schwarz: {
    placeholder: 'Search Weiss Schwarz: Frieren, Hololive, SSP, SP…',
    tip: 'Try SSP, SP, Signed, Trial Deck (TD), or series shortcuts (Quints, Bocchi, Azur, SAO).',
    chips: ['Frieren', 'Hololive', 'SSP', 'SP', 'Azur Lane'],
    phrases: {},
    terms: {
      sig: 'SP',
      signed: 'SP',
      quints: 'Quintessential Quintuplets',
      bocchi: 'Bocchi the Rock',
      azur: 'Azur Lane',
      fgo: 'Fate/Grand Order',
      sao: 'Sword Art Online',
    },
    pairedTerms: {
      td: 'Trial Deck',
      cx: 'Climax',
    },
  },

  force_of_will: {
    placeholder: 'Search Force of Will: Ruler, Cheshire Cat, Marvel Rare…',
    tip: 'Try Ruler names, Full Art (FA), Marvel Rare (MR), or cluster names.',
    chips: ['Cheshire Cat', 'Ruler', 'Alice', 'Kaguya', 'Zero'],
    phrases: {
      'full art': 'Full Art',
    },
    terms: {
      fullart: 'Full Art',
    },
    pairedTerms: {
      fa: 'Full Art',
      mr: 'Marvel Rare',
    },
  },

  world_of_warcraft: {
    placeholder: 'Search WoW TCG: Spectral Tiger, Arthas, Illidan, Loot…',
    tip: 'Try Loot cards, Hero names, Raid bosses, or expansion sets.',
    chips: ['Spectral Tiger', 'Illidan', 'Arthas', 'Wrathgate', 'Sylvanas'],
    phrases: {},
    terms: {
      lich: 'Lich King',
    },
    pairedTerms: {},
  },

  battle_spirits_saga: {
    placeholder: 'Search Battle Spirits Saga: Siegwurm, BSS01, SPR, X Rare…',
    tip: 'Try set codes (BSS01-001), SPR (Special Rare), Saga Rare, or X Rare (XR).',
    chips: ['Siegwurm', 'BSS01', 'Special Rare', 'X Rare', 'Saga'],
    phrases: {},
    terms: {
      spr: 'Special Rare',
      xrare: 'X Rare',
    },
    pairedTerms: {
      xr: 'X Rare',
    },
    normalizeCode: BSS_CODE,
  },

  final_fantasy: {
    placeholder: 'Search Final Fantasy TCG: Cloud, Sephiroth, Opus, 17-037…',
    tip: 'Try Opus numbers, card codes (17-037), Legend, Hero, or Full Art (FA).',
    chips: ['Cloud', 'Sephiroth', 'Tifa', 'Opus', 'Lightning'],
    phrases: {
      'full art': 'Full Art',
    },
    terms: {
      seph: 'Sephiroth',
      fullart: 'Full Art',
    },
    pairedTerms: {
      fa: 'Full Art',
    },
    normalizeCode: finalFantasyCodeNormalizer,
  },

  star_wars_destiny: {
    placeholder: 'Search Star Wars Destiny: Darth Vader, Luke, Millenium Falcon…',
    tip: 'Search by character, vehicle, upgrade, or set name.',
    chips: ['Darth Vader', 'Luke Skywalker', 'Boba Fett', 'Rey', 'Kylo Ren'],
    phrases: {},
    terms: {
      vader: 'Darth Vader',
      boba: 'Boba Fett',
    },
    pairedTerms: {},
  },

  the_spoils: {
    placeholder: 'Search The Spoils: card names, factions, or sets…',
    tip: 'Search by card name, faction (Arcanist, Banker, Gearsmith, Rogue, Warlord), or set.',
    chips: ['Banker', 'Arcanist', 'Warlord', 'Ungodly Mess', 'Gearsmith'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  my_little_pony: {
    placeholder: 'Search My Little Pony CCG: Twilight Sparkle, Rainbow Dash…',
    tip: 'Search by Mane 6 character, foil rarity, or expansion.',
    chips: ['Twilight Sparkle', 'Rainbow Dash', 'Pinkie Pie', 'Fluttershy', 'Princess Luna'],
    phrases: {},
    terms: {
      twilight: 'Twilight Sparkle',
      dash: 'Rainbow Dash',
    },
    pairedTerms: {},
  },

  dragon_born: {
    placeholder: 'Search Dragoborne: banner, dragon, or card name…',
    tip: 'Search by card name, color banner, or booster set.',
    chips: ['Dragon', 'Surge of Titans', 'Angel', 'Vampire', 'Knight'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  shadowverse_evolve: {
    placeholder: 'Search Shadowverse: Evolve: Forte, Daria, BP06, SL, Leader…',
    tip: 'Try set codes (BP06-069), SL (Super Legendary), Ultimate, Leader, or Evolved.',
    chips: ['Forte', 'Daria', 'Super Legendary', 'Leader', 'Evolved'],
    phrases: {
      'alt art': 'Alternate Art',
    },
    terms: {
      altart: 'Alternate Art',
      superleg: 'Super Legendary',
    },
    pairedTerms: {
      sl: 'Super Legendary',
      lg: 'Legendary',
      ld: 'Leader',
    },
    normalizeCode: SHADOWVERSE_CODE,
  },

  grand_archive: {
    placeholder: 'Search Grand Archive: Lorraine, Silvie, CSR, CPR…',
    tip: 'Try Collector rarities (CSR, CUR, CPR), champions, or regalia.',
    chips: ['Lorraine', 'Silvie', 'CSR', 'Tristan', 'Rai'],
    phrases: {
      'alt art': 'Alternate Art',
    },
    terms: {
      altart: 'Alternate Art',
    },
    pairedTerms: {},
  },

  universus: {
    placeholder: 'Search UniVersus: All Might, Deku, Godzilla, Attack on Titan…',
    tip: 'Try series shortcuts (MHA, AOT, YYH, Critical Role), Character, or XR.',
    chips: ['All Might', 'Izuku Midoriya', 'Bakugo', 'Godzilla', 'Attack on Titan'],
    phrases: {},
    terms: {
      mha: 'My Hero Academia',
      aot: 'Attack on Titan',
      yyh: 'Yu Yu Hakusho',
      deku: 'Izuku Midoriya',
    },
    pairedTerms: {},
  },

  buddyfight: {
    placeholder: 'Search BuddyFight: Drum Bunker Dragon, Bal Dragon, Buddy Rare…',
    tip: 'Try World names, Buddy Rare (BR), Secret, or monster names.',
    chips: ['Drum Bunker', 'Bal Dragon', 'Batzz', 'Gargantua', 'Jackknife'],
    phrases: {},
    terms: {},
    pairedTerms: {
      br: 'Buddy Rare',
    },
  },

  wixoss: {
    placeholder: 'Search WIXOSS: Tama, Piruluk, LRIG, DiR…',
    tip: 'Try LRIG names, DiR, LRP, Secret, or Diva series sets.',
    chips: ['Tama', 'Piruluk', 'Hirana', 'LRIG', 'Secret'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  hololive: {
    placeholder: 'Search hololive OCG: Suisei, Pekora, hBP01-041, Oshi…',
    tip: 'Try card codes (hBP01-041), Oshi, OUR, OSR, or talent nicknames (Suisei, Pekora, Gura).',
    chips: ['Hoshimachi Suisei', 'Usada Pekora', 'Nekomata Okayu', 'Takanashi Kiara', 'hBP01'],
    phrases: {},
    terms: {
      suisei: 'Hoshimachi Suisei',
      pekora: 'Usada Pekora',
      gura: 'Gawr Gura',
      marine: 'Houshou Marine',
      miko: 'Sakura Miko',
    },
    pairedTerms: {},
    normalizeCode: hololiveCodeNormalizer,
  },

  elestrals: {
    placeholder: 'Search Elestrals: Stellar, Centaurbor, Hydrake, Full Art…',
    tip: 'Try Stellar, Full Art, Spirit, or Elestral names.',
    chips: ['Stellar', 'Hydrake', 'Centaurbor', 'Majesea', 'Full Art'],
    phrases: {
      'full art': 'Full Art',
    },
    terms: {
      fullart: 'Full Art',
    },
    pairedTerms: {
      fa: 'Full Art',
    },
  },

  metazoo: {
    placeholder: 'Search MetaZoo: Mothman, Cryptid Nation, Full Holo…',
    tip: 'Try Cryptid names, Full Holo, 1st Edition, or set names (Cryptid Nation, Nightfall).',
    chips: ['Mothman', 'Cryptid Nation', 'Full Holo', 'Sam Sinclair', 'Nightfall'],
    phrases: {},
    terms: {
      cn: 'Cryptid Nation',
    },
    pairedTerms: {},
  },

  alpha_clash: {
    placeholder: 'Search Alpha Clash: Contender, Clarity, Clash Rare…',
    tip: 'Search by Contender, Clashground, rarity, or expansion.',
    chips: ['Contender', 'Clarity', 'Harbinger', 'Dragon', 'Promo'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  rush_of_ikorr: {
    placeholder: 'Search Rush of Ikorr: Avatar, Champion, Mythic…',
    tip: 'Search by card name, pantheon, or rarity.',
    chips: ['Avatar', 'Zeus', 'Anubis', 'Thor', 'Promo'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  cookierun: {
    placeholder: 'Search CookieRun: Braverse: GingerBrave, Pure Vanilla, Dark Cacao…',
    tip: 'Try Cookie names, Secret Rare, or booster set names.',
    chips: ['GingerBrave', 'Pure Vanilla', 'Dark Cacao', 'Hollyberry', 'Sea Fairy'],
    phrases: {},
    terms: {
      pvc: 'Pure Vanilla',
    },
    pairedTerms: {},
  },

  godzilla: {
    placeholder: 'Search Godzilla Card Game: Godzilla, King Ghidorah, Mothra…',
    tip: 'Search by Kaiju name, era (Heisei, Showa, Minus One), or rarity.',
    chips: ['Godzilla', 'King Ghidorah', 'Mothra', 'Mechagodzilla', 'Destoroyah'],
    phrases: {},
    terms: {
      ghidorah: 'King Ghidorah',
    },
    pairedTerms: {},
  },

  dragon_ball_z: {
    placeholder: 'Search Dragon Ball Z TCG: Goku, Vegeta, Gohan, Super Saiyan…',
    tip: 'Try character names, Saga sets, or Ultra Rare.',
    chips: ['Goku', 'Vegeta', 'Gohan', 'Frieza', 'Cell'],
    phrases: {},
    terms: {
      ssj: 'Super Saiyan',
    },
    pairedTerms: {},
  },

  naruto: {
    placeholder: 'Search Naruto Card Game: Naruto, Sasuke, Itachi, Kakashi…',
    tip: 'Try shinobi names, Super Rare, or classic CCG sets.',
    chips: ['Chakra Card', 'NYCC', 'Gen Con', 'Promotion Cards'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  kryptik: {
    placeholder: 'Search Kryptik TCG: Genesis, Wicked Prophecy, Alternate Art…',
    tip: 'Search by creature name, set, or Alternate Art.',
    chips: ['Genesis', 'Wicked Prophecy', 'Kryptik', 'Wikolia', 'Promo'],
    phrases: {
      'alt art': 'Alternate Art',
    },
    terms: {
      altart: 'Alternate Art',
    },
    pairedTerms: {
      aa: 'Alternate Art',
    },
  },

  akora: {
    placeholder: 'Search Akora TCG: Alchemy, Shards, Relic…',
    tip: 'Search by Akora name, element, or expansion.',
    chips: ['Alchemy', 'Dragon', 'Relic', 'Promo', 'Full Art'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  lightseekers: {
    placeholder: 'Search Lightseekers TCG: Hero, Order, Awakening…',
    tip: 'Search by Hero, Order, Action card, or set.',
    chips: ['Awakening', 'Mythical', 'Kindred', 'Hero', 'Gatox'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  bakugan: {
    placeholder: 'Search Bakugan TCG: Dragonoid, Hydranoid, Baku-Gear…',
    tip: 'Search by Bakugan name, faction (Pyrus, Darkus, Ventus), or set.',
    chips: ['Dragonoid', 'Hydranoid', 'Nillious', 'Pyrus', 'Darkus'],
    phrases: {},
    terms: {
      drago: 'Dragonoid',
    },
    pairedTerms: {},
  },

  age_of_sigmar_champions: {
    placeholder: 'Search Warhammer Champions: Stormcast, Chaos, Death, Destruction…',
    tip: 'Search by Grand Alliance, Champion, Blessing, or Unit.',
    chips: ['Savagery', 'Chaos', 'Death', 'Destruction', 'Champion'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  gate_ruler: {
    placeholder: 'Search Gate Ruler: Ruler, Highlander, Overlord…',
    tip: 'Search by Ruler, Unit, Event, or set.',
    chips: ['Ruler', 'Dragon', 'Highlander', 'Promo', 'Legend'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  argent_saga: {
    placeholder: 'Search Argent Saga TCG: Champion, Spirit, Betrayal…',
    tip: 'Search by Champion, Shard, Spirit, or expansion.',
    chips: ['Champion', 'Spirit', 'Betrayal', 'Revelation', 'Promo'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  metax: {
    placeholder: 'Search MetaX TCG: Batman, Superman, Green Lantern, Attack on Titan…',
    tip: 'Search by character, franchise, or rarity.',
    chips: ['Batman', 'Superman', 'Green Lantern', 'Joker', 'Wonder Woman'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  caster_chronicles: {
    placeholder: 'Search The Caster Chronicles: Caster, Servant, Foil…',
    tip: 'Search by Caster, Servant, or expansion name.',
    chips: ['Caster', 'Servant', 'Dragon', 'Promo', 'Full Art'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  exodus: {
    placeholder: 'Search Exodus TCG: Drifter, Symmetry, Energy…',
    tip: 'Search by card name, set, or rarity.',
    chips: ['Drifter', 'Dragon', 'Threshold of Time', 'Torn Asunder', 'Promo'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  transformers: {
    placeholder: 'Search Transformers TCG: Optimus Prime, Megatron, Bumblebee…',
    tip: 'Search by Autobot, Decepticon, Battle Card, or Wave.',
    chips: ['Optimus Prime', 'Megatron', 'Bumblebee', 'Starscream', 'Grimlock'],
    phrases: {},
    terms: {
      optimus: 'Optimus Prime',
    },
    pairedTerms: {},
  },

  munchkin: {
    placeholder: 'Search Munchkin CCG: Hero, Monster, Loot…',
    tip: 'Search by Hero, Monster, Loot, or expansion.',
    chips: ['Dragon', 'Wizard', 'Warrior', 'Thief', 'Loot'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  hellbreak: {
    placeholder: 'Search Hellbreak: card names, factions, or rarities…',
    tip: 'Search by card name, type, or set.',
    chips: ['Demon', 'Angel', 'Promo', 'Dawn of Terror', 'Jason'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },

  chrono_clash: {
    placeholder: 'Search Chrono Clash System: Naruto, Eva, Godzilla, Battler…',
    tip: 'Search by franchise, Battler, Guardian, or set.',
    chips: ['Naruto', 'Godzilla', 'Evangelion', 'Sasuke', 'Team 7'],
    phrases: {},
    terms: {
      eva: 'Evangelion',
    },
    pairedTerms: {},
  },

  zombie_world_order: {
    placeholder: 'Search Zombie World Order: Survivor, Zombie, Gear…',
    tip: 'Search by card name, type, or set.',
    chips: ['Zombie', 'Foxy Idol', 'Master Ninja', 'Immortal', 'Foil'],
    phrases: {},
    terms: {},
    pairedTerms: {},
  },
});

const DEFAULT_PROFILE = Object.freeze({
  placeholder: 'Search cards, sets, numbers…',
  tip: 'Search by card name, collector number, set, or rarity.',
  chips: [],
  phrases: {},
  terms: {},
  pairedTerms: {},
});

/** Return the community profile for `gameId`, falling back cleanly for unknown ids. */
export function tcgSearchProfile(gameId = 'pokemon') {
  return TCG_SEARCH_PROFILES[gameId] || DEFAULT_PROFILE;
}

/** Dynamic, game-authentic placeholder for the search input. */
export function tcgSearchPlaceholder(gameId = 'pokemon', gameName = '') {
  const profile = TCG_SEARCH_PROFILES[gameId];
  if (profile?.placeholder) return profile.placeholder;
  return gameName ? `Search ${gameName} cards, sets, numbers…` : DEFAULT_PROFILE.placeholder;
}

/** Curated popular community searches for the empty-focus panel (fallback when daily trending has fewer items). */
export function tcgPopularChips(gameId = 'pokemon') {
  return tcgSearchProfile(gameId).chips || [];
}

/**
 * Merge live daily trending search items with per-game curated fallback chips.
 * - Live items always come first, deduplicated case-insensitively.
 * - Remaining slots up to `limit` are padded from `tcgPopularChips(gameId)` so
 *   all 54 TCGs always show a full, crisp set of trending suggestions.
 */
export function resolveTrendingChips(liveItems = [], gameId = 'pokemon', limit = 5) {
  const cap = Math.max(1, Math.min(10, Number(limit) || 5));
  const seen = new Set();
  const chips = [];
  let hasLive = false;
  let hasDaily = false;

  if (Array.isArray(liveItems)) {
    for (const raw of liveItems) {
      const text = typeof raw === 'string'
        ? raw.trim()
        : String(raw?.query || '').trim();
      if (text.length < 2 || text.length > 36) continue;
      const key = text.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      const win = typeof raw === 'object' && raw !== null && raw.window ? String(raw.window) : '24h';
      chips.push({ query: text, live: true, window: win });
      hasLive = true;
      if (win === '24h') hasDaily = true;
      if (chips.length >= cap) break;
    }
  }

  if (chips.length < cap) {
    for (const fallback of tcgPopularChips(gameId)) {
      const text = String(fallback || '').trim();
      if (!text) continue;
      const key = text.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      chips.push({ query: text, live: false, window: null });
      if (chips.length >= cap) break;
    }
  }

  return { chips, hasLive, hasDaily };
}

/** Compact one-line syntax tip for the active TCG. */
export function tcgSearchTip(gameId = 'pokemon') {
  return tcgSearchProfile(gameId).tip || DEFAULT_PROFILE.tip;
}

function escapeRegExp(value) {
  return String(value).replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/**
 * Expand TCG-community nicknames, set codes, rarity shorthands, and card-code
 * formats for `gameId`.
 *
 * Guarantees:
 * - Strictly scoped to `gameId` (zero cross-game collisions).
 * - 2-char shorthands (`pairedTerms`) ONLY expand when the query has >= 2
 *   whitespace-separated tokens so mid-word prefix typing is never hijacked.
 * - Never mutates queries that have no match (`didExpand: false`).
 * - Deduplicates replacement tokens so repeated slang never bloats the query.
 */
export function expandCommunityQuery(rawQuery, gameId = 'pokemon') {
  const raw = String(rawQuery || '').trim();
  if (!raw) {
    return { raw: '', expanded: '', didExpand: false, matches: [] };
  }
  const profile = tcgSearchProfile(gameId);
  const matches = [];
  let text = raw;

  // 1. Card-code normalization (e.g. `op5 119` -> `OP05-119`, `wtr 001` -> `WTR001`).
  if (typeof profile.normalizeCode === 'function') {
    text = profile.normalizeCode(text, matches);
  }

  // 2. Multi-word community phrases (e.g. `bubble mew`, `sad robot`, `gear 5`).
  const phrases = profile.phrases || {};
  for (const [phrase, replacement] of Object.entries(phrases)) {
    if (text.toLowerCase().includes(replacement.toLowerCase())) continue;
    const re = new RegExp(`(?<![\\p{L}\\p{N}])${escapeRegExp(phrase)}(?![\\p{L}\\p{N}])`, 'giu');
    text = text.replace(re, (matched) => {
      matches.push({ from: matched, to: replacement });
      return replacement;
    });
  }

  // 3. Single-token aliases (3+ char `terms` always; 2-char `pairedTerms` only in multi-token queries).
  const terms = profile.terms || {};
  const pairedTerms = profile.pairedTerms || {};
  const tokens = text.split(/\s+/).filter(Boolean);
  const allowPaired = tokens.length >= 2;

  const rawLower = text.toLowerCase();
  const rewritten = tokens.map((token) => {
    const key = token.toLowerCase();
    const mapped = Object.prototype.hasOwnProperty.call(terms, key)
      ? terms[key]
      : (allowPaired && Object.prototype.hasOwnProperty.call(pairedTerms, key) ? pairedTerms[key] : null);
    if (!mapped) return token;
    const mappedLower = mapped.toLowerCase();
    if (mappedLower === key || rawLower.includes(mappedLower)) return token;
    matches.push({ from: token, to: mapped });
    return mapped;
  });

  const expanded = rewritten.join(' ').replace(/\s+/g, ' ').trim();
  const didExpand = matches.length > 0 && expanded.toLowerCase() !== raw.toLowerCase();
  return { raw, expanded: didExpand ? expanded : raw, didExpand, matches: didExpand ? matches : [] };
}

/** Human-readable summary of community expansions, e.g. `BEWD → Blue-Eyes White Dragon`. */
export function formatExpansionSummary(matches = []) {
  if (!Array.isArray(matches) || !matches.length) return '';
  const seen = new Set();
  const parts = [];
  for (const item of matches) {
    if (!item?.from || !item?.to) continue;
    const key = `${item.from.toLowerCase()}=>${item.to.toLowerCase()}`;
    if (seen.has(key)) continue;
    seen.add(key);
    parts.push(`${item.from} → ${item.to}`);
    if (parts.length >= 2) break;
  }
  return parts.join(' · ');
}

function readAllRecent(storage) {
  const store = storage || (typeof window !== 'undefined' ? window.localStorage : null);
  if (!store) return {};
  try {
    const parsed = JSON.parse(store.getItem(RECENT_STORAGE_KEY) || '{}');
    return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? parsed : {};
  } catch (_) {
    return {};
  }
}

function writeAllRecent(data, storage) {
  const store = storage || (typeof window !== 'undefined' ? window.localStorage : null);
  if (!store) return;
  try {
    store.setItem(RECENT_STORAGE_KEY, JSON.stringify(data));
  } catch (_) {
    // Private browsing or quota full — ignore cleanly.
  }
}

/** Read recent searches for `gameId` (newest first, up to 5). */
export function readRecentSearches(gameId = 'pokemon', storage = null) {
  const all = readAllRecent(storage);
  const list = Array.isArray(all[gameId]) ? all[gameId] : [];
  return list
    .map((entry) => String(entry || '').trim())
    .filter((entry) => entry.length >= 2 && entry.length <= MAX_RECENT_CHARS)
    .slice(0, MAX_RECENT);
}

/** Remember a submitted or picked search query for `gameId`. */
export function rememberRecentSearch(gameId = 'pokemon', query = '', storage = null) {
  const clean = String(query || '').trim().slice(0, MAX_RECENT_CHARS);
  if (clean.length < 2) return readRecentSearches(gameId, storage);
  const all = readAllRecent(storage);
  const current = readRecentSearches(gameId, storage);
  const next = [
    clean,
    ...current.filter((item) => item.toLowerCase() !== clean.toLowerCase()),
  ].slice(0, MAX_RECENT);
  all[gameId] = next;
  writeAllRecent(all, storage);
  return next;
}

/** Clear saved recent searches for `gameId`. */
export function clearRecentSearches(gameId = 'pokemon', storage = null) {
  const all = readAllRecent(storage);
  if (Object.prototype.hasOwnProperty.call(all, gameId)) {
    delete all[gameId];
    writeAllRecent(all, storage);
  }
  return [];
}

/** True when a global `/` keypress should focus the main search input. */
export function shouldFocusSearchOnSlash(event, activeElement = null) {
  if (!event || event.key !== '/' || event.ctrlKey || event.metaKey || event.altKey || event.defaultPrevented) {
    return false;
  }
  const el = activeElement || event.target;
  if (!el) return true;
  const tag = String(el.tagName || '').toLowerCase();
  if (tag === 'input' || tag === 'textarea' || tag === 'select') return false;
  if (el.isContentEditable) return false;
  if (typeof el.closest === 'function' && el.closest('[role="dialog"], [contenteditable="true"]')) return false;
  return true;
}
