/**
 * Parse and format decklists in the text and JSON styles players already use.
 * Auto-detects format when parsing and suggests up to three guesses for unknown lines.
 */

import { foldText } from './deck-index.js';
import { getFormatRules, sectionFor } from './deck-rules.js';

const SECTION_HEADING_MAP = new Map([
  ['main', 'main'],
  ['deck', 'main'],
  ['main deck', 'main'],
  ['maindeck', 'main'],
  ['main board', 'main'],
  ['mainboard', 'main'],
  ['pokemon', 'main'],
  ['trainer', 'main'],
  ['energy', 'main'],
  ['creatures', 'main'],
  ['spells', 'main'],
  ['lands', 'main'],
  ['side', 'side'],
  ['sideboard', 'side'],
  ['side deck', 'side'],
  ['extra', 'extra'],
  ['extra deck', 'extra'],
  ['leader', 'leader'],
  ['leaders', 'leader'],
  ['base', 'base'],
  ['legend', 'legend'],
  ['champion', 'champion'],
  ['rune', 'runes'],
  ['runes', 'runes'],
  ['battlefield', 'battlefields'],
  ['battlefields', 'battlefields'],
  ['hero', 'hero'],
  ['egg', 'eggs'],
  ['eggs', 'eggs'],
  ['digi egg', 'eggs'],
  ['digi eggs', 'eggs'],
  ['digitama', 'eggs'],
  ['z', 'z'],
  ['z deck', 'z'],
  ['resource', 'resource'],
  ['resources', 'resource'],
  ['ap', 'ap'],
  ['action point', 'ap'],
  ['ride', 'ride'],
  ['ride deck', 'ride'],
  ['lb', 'lb'],
  ['limit break', 'lb'],
  ['evolve', 'evolve'],
  ['evolve deck', 'evolve'],
  ['material', 'material'],
  ['material deck', 'material'],
  ['avatar', 'avatar'],
  ['spellbook', 'spellbook'],
  ['atlas', 'atlas'],
  ['commander', 'commander'],
  ['commanders', 'commander'],
  ['bench', 'bench'],
  ['maybe', 'bench'],
  ['maybeboard', 'bench'],
]);

const SECTION_LABELS = {
  main: 'Main',
  side: 'Sideboard',
  extra: 'Extra',
  leader: 'Leader',
  base: 'Base',
  legend: 'Legend',
  champion: 'Champion',
  runes: 'Runes',
  battlefields: 'Battlefields',
  hero: 'Hero',
  eggs: 'Digi-Eggs',
  z: 'Z-Deck',
  resource: 'Resource',
  ap: 'AP',
  ride: 'Ride Deck',
  lb: 'LB',
  evolve: 'Evolve',
  material: 'Material',
  avatar: 'Avatar',
  spellbook: 'Spellbook',
  atlas: 'Atlas',
  commander: 'Commander',
  bench: 'Maybe',
};

const TEXT_STYLES = {
  pokemon: [{ id: 'limitless', label: 'Pokémon / Trainer / Energy' }],
  magic: [{ id: 'arena', label: 'Deck / Sideboard' }],
  one_piece: [
    { id: 'compact', label: 'Compact (4xOP01-016)' },
    { id: 'full', label: 'With name (4 OP01-016 Nami)' },
  ],
  dragon_ball_super: [
    { id: 'compact', label: 'Compact (4xFB01-001)' },
    { id: 'full', label: 'With name (4 FB01-001 Name)' },
  ],
  digimon: [
    { id: 'standard', label: 'Standard' },
    { id: 'tts', label: 'TTS JSON' },
  ],
  lorcana: [{ id: 'standard', label: 'Standard' }],
  star_wars: [
    { id: 'swudb', label: 'SWUDB JSON' },
    { id: 'melee', label: 'Melee' },
  ],
  riftbound: [{ id: 'standard', label: 'Standard' }],
  flesh_and_blood: [{ id: 'fabrary', label: 'Standard' }],
  gundam: [{ id: 'standard', label: 'Standard' }],
  yugioh: [
    { id: 'standard', label: 'Standard' },
    { id: 'ydk', label: 'YDK' },
  ],
};

const DEFAULT_STYLES = [{ id: 'standard', label: 'Standard' }];

export function textStyles(game) {
  const id = String(game || '').trim().toLowerCase();
  return TEXT_STYLES[id] || DEFAULT_STYLES;
}

function normCode(value) {
  return String(value ?? '').trim().toUpperCase().replace(/\s+/g, '');
}

function formatNumberToken(num) {
  return String(num ?? '').trim().toUpperCase();
}

function buildLookup(index) {
  const cards = Array.isArray(index?.cards)
    ? index.cards
    : (index?.byKey instanceof Map ? [...index.byKey.values()] : []);
  const byNumber = new Map();
  const byCompactNumber = new Map();
  const byCardId = new Map();
  const byPasscode = new Map();
  const bySetNumber = new Map();
  const byName = new Map();
  const byFullName = new Map();
  const byNamePitch = new Map();
  const byKey = new Map();
  const searchRows = [];

  for (const card of cards) {
    if (!card) continue;
    if (card.key) byKey.set(String(card.key).toUpperCase(), card);
    if (card.cardId != null && card.cardId !== '') byCardId.set(String(card.cardId), card);
    const pass = card.stats?.passcode ?? card.passcode;
    if (pass != null && pass !== '') byPasscode.set(String(pass), card);

    const num = normCode(card.number);
    if (num) {
      if (!byNumber.has(num)) byNumber.set(num, card);
      const compact = foldText(card.number).replace(/ +/g, '');
      if (compact && !byCompactNumber.has(compact)) byCompactNumber.set(compact, card);
    }

    const setCode = normCode(card.stats?.setCode ?? card.setCode ?? card.set);
    if (setCode && card.number) {
      const k1 = `${setCode}::${normCode(card.number)}`;
      const k2 = `${setCode}::${String(card.number).trim().replace(/^0+/, '').toUpperCase()}`;
      if (!bySetNumber.has(k1)) bySetNumber.set(k1, card);
      if (!bySetNumber.has(k2)) bySetNumber.set(k2, card);
    }

    const fname = foldText(card.name);
    if (fname && !byName.has(fname)) byName.set(fname, card);

    const sub = String(card.subtitle ?? card.stats?.subtitle ?? '').trim();
    if (sub) {
      const full = foldText(`${card.name} ${sub}`);
      if (full && !byFullName.has(full)) byFullName.set(full, card);
    }

    const pRaw = String(card.stats?.pitch ?? '').trim().toLowerCase();
    const pName = pRaw === '1' || pRaw === 'r' || pRaw === 'red'
      ? 'red'
      : (pRaw === '2' || pRaw === 'y' || pRaw === 'yellow'
        ? 'yellow'
        : (pRaw === '3' || pRaw === 'b' || pRaw === 'blue' ? 'blue' : ''));
    if (pName && fname) {
      const npKey = `${fname}::${pName}`;
      if (!byNamePitch.has(npKey)) byNamePitch.set(npKey, card);
      // Also strip trailing (red)/(yellow)/(blue) if already embedded in card.name.
      const base = foldText(String(card.name).replace(/\s*\((red|yellow|blue)\)\s*$/i, ''));
      if (base && !byNamePitch.has(`${base}::${pName}`)) byNamePitch.set(`${base}::${pName}`, card);
    }

    if (Array.isArray(card.printings)) {
      for (const p of card.printings) {
        const pid = Array.isArray(p) ? p[0] : p?.cardId;
        if (pid != null && pid !== '' && !byCardId.has(String(pid))) {
          byCardId.set(String(pid), card);
        }
      }
    }

    searchRows.push({
      card,
      foldedName: fname,
      foldedNumber: foldText(card.number),
      compactNumber: foldText(card.number).replace(/ +/g, ''),
      foldedSet: foldText(card.set),
    });
  }

  return { byKey, byNumber, byCompactNumber, byCardId, byPasscode, bySetNumber, byName, byFullName, byNamePitch, searchRows };
}

function guessCards(text, lookup, limit = 3) {
  const q = foldText(text);
  if (!q || !lookup.searchRows.length) return [];
  const tokens = q.split(' ').filter(Boolean);
  const scored = [];
  for (const row of lookup.searchRows) {
    let score = 0;
    if (row.foldedNumber && row.foldedNumber === q) score += 100;
    else if (row.foldedName && row.foldedName.startsWith(q)) score += 60;
    else if (row.foldedName && row.foldedName.includes(q)) score += 40;
    for (const tok of tokens) {
      if (row.foldedName.includes(tok)) score += 12;
      else if (row.foldedNumber.includes(tok) || row.compactNumber.includes(tok)) score += 10;
      else if (row.foldedSet.includes(tok)) score += 4;
    }
    if (score > 0) scored.push({ card: row.card, score });
  }
  scored.sort((a, b) => b.score - a.score || String(a.card.name).localeCompare(String(b.card.name)));
  return scored.slice(0, limit).map((s) => ({
    key: s.card.key,
    cardId: s.card.cardId,
    name: s.card.name,
    number: s.card.number,
    set: s.card.set,
  }));
}

function makeItem(card, section, qty) {
  return {
    key: card.key || card.number || card.name,
    cardId: card.cardId != null ? String(card.cardId) : '',
    name: card.name || '',
    number: card.number || '',
    set: card.set || '',
    section,
    qty,
  };
}

function mergeItems(items) {
  const map = new Map();
  const out = [];
  for (const item of items) {
    const k = `${item.section}::${item.key}::${item.cardId}`;
    const prev = map.get(k);
    if (prev) prev.qty += item.qty;
    else {
      const copy = { ...item };
      map.set(k, copy);
      out.push(copy);
    }
  }
  return out;
}

function looksLikeCardNumber(token) {
  const t = String(token || '').trim();
  if (!t || t.length > 24) return false;
  // Matches OP01-016, EX9-013, ST04-008, FB01-001, SOR-001, UA01/001, 1-001H, 001/189, 123.
  return /^[A-Za-z]{1,6}[-_]?\d+[A-Za-z0-9/_-]*$/.test(t)
    || /^\d{1,3}[-/]\d+[A-Za-z0-9/_-]*$/.test(t)
    || /^\d{1,5}[A-Za-z]?$/.test(t);
}

function resolveCard(rawText, lookup) {
  const cleaned = String(rawText || '').trim();
  if (!cleaned) return null;

  // Exact key / cardId / passcode / number.
  const upper = cleaned.toUpperCase();
  if (lookup.byKey.has(upper)) return lookup.byKey.get(upper);
  if (lookup.byCardId.has(cleaned)) return lookup.byCardId.get(cleaned);
  if (lookup.byPasscode.has(cleaned)) return lookup.byPasscode.get(cleaned);
  const compactUpper = normCode(cleaned);
  if (lookup.byNumber.has(compactUpper)) return lookup.byNumber.get(compactUpper);
  const compactFold = foldText(cleaned).replace(/ +/g, '');
  if (lookup.byCompactNumber.has(compactFold)) return lookup.byCompactNumber.get(compactFold);

  // Pitch suffix: "Ignite (red)"
  const pitchMatch = cleaned.match(/^(.+?)\s*\((red|yellow|blue)\)\s*$/i);
  if (pitchMatch) {
    const base = foldText(pitchMatch[1]);
    const p = pitchMatch[2].toLowerCase();
    if (lookup.byNamePitch.has(`${base}::${p}`)) return lookup.byNamePitch.get(`${base}::${p}`);
  }

  // Exact full name ("Aladdin - Street Rat" or "Han Solo | Audacious Smuggler").
  const fullFold = foldText(cleaned);
  if (lookup.byFullName.has(fullFold)) return lookup.byFullName.get(fullFold);
  if (lookup.byName.has(fullFold)) return lookup.byName.get(fullFold);

  const tokens = cleaned.split(/\s+/).filter(Boolean);

  // Pokémon / multi-token trailing SET NUM: "Charcadet SSP 32" or "Pikachu SWSH 020"
  if (tokens.length >= 3) {
    const numTok = tokens[tokens.length - 1];
    const setTok = tokens[tokens.length - 2];
    if (looksLikeCardNumber(numTok) && /^[A-Za-z0-9-]{2,8}$/.test(setTok)) {
      const k1 = `${normCode(setTok)}::${normCode(numTok)}`;
      const k2 = `${normCode(setTok)}::${numTok.replace(/^0+/, '').toUpperCase()}`;
      if (lookup.bySetNumber.has(k1)) return lookup.bySetNumber.get(k1);
      if (lookup.bySetNumber.has(k2)) return lookup.bySetNumber.get(k2);
      const nameOnly = foldText(tokens.slice(0, -2).join(' '));
      if (lookup.byName.has(nameOnly)) return lookup.byName.get(nameOnly);
    }
  }

  // First token is a card number: "OP01-016 Nami"
  if (tokens.length >= 2 && looksLikeCardNumber(tokens[0])) {
    const n1 = normCode(tokens[0]);
    if (lookup.byNumber.has(n1)) return lookup.byNumber.get(n1);
    const nc = foldText(tokens[0]).replace(/ +/g, '');
    if (lookup.byCompactNumber.has(nc)) return lookup.byCompactNumber.get(nc);
  }

  // Last token is a card number: "BlitzGreymon EX9-013"
  if (tokens.length >= 2 && looksLikeCardNumber(tokens[tokens.length - 1])) {
    const nLast = normCode(tokens[tokens.length - 1]);
    if (lookup.byNumber.has(nLast)) return lookup.byNumber.get(nLast);
    const nc = foldText(tokens[tokens.length - 1]).replace(/ +/g, '');
    if (lookup.byCompactNumber.has(nc)) return lookup.byCompactNumber.get(nc);
    const nameOnly = foldText(tokens.slice(0, -1).join(' '));
    if (lookup.byName.has(nameOnly)) return lookup.byName.get(nameOnly);
  }

  // Fallback: any token matching a known card number.
  for (const tok of tokens) {
    if (!looksLikeCardNumber(tok)) continue;
    const nt = normCode(tok);
    if (lookup.byNumber.has(nt)) return lookup.byNumber.get(nt);
  }

  return null;
}

function resolveSectionFromHeading(line) {
  const cleaned = String(line || '').trim();
  if (!cleaned) return null;
  // Strip optional count or colon, e.g. "Pokémon: 13", "SIDEBOARD:", "Main (50)".
  const head = cleaned
    .replace(/\s*\(\d+\)\s*$/, '')
    .replace(/:\s*\d*\s*$/, '')
    .replace(/\s+\d+\s*$/, '');
  const folded = foldText(head);
  return SECTION_HEADING_MAP.get(folded) || null;
}

function resolveCardSection(card, currentSection, explicitHeading, format) {
  if (explicitHeading && currentSection && currentSection !== 'main') return currentSection;
  return sectionFor(card, format);
}

function parseYdk(text, lookup, format) {
  const items = [];
  const unknown = [];
  let section = 'main';
  const lines = text.split(/\r?\n/);
  for (let i = 0; i < lines.length; i += 1) {
    const raw = lines[i].trim();
    if (!raw || raw.startsWith('#created')) continue;
    if (raw === '#main') { section = 'main'; continue; }
    if (raw === '#extra') { section = 'extra'; continue; }
    if (raw === '!side') { section = 'side'; continue; }
    if (raw.startsWith('#')) continue;
    const card = resolveCard(raw, lookup);
    if (!card) {
      unknown.push({ line: i + 1, text: raw, guesses: guessCards(raw, lookup) });
      continue;
    }
    const target = section === 'side' ? 'side' : (section === 'extra' ? 'extra' : sectionFor(card, format));
    items.push(makeItem(card, target, 1));
  }
  return { items: mergeItems(items), unknown, style: 'ydk' };
}

function parseSwudbJson(obj, lookup, format) {
  const items = [];
  const unknown = [];
  let lineNo = 0;

  const ingest = (entry, sec) => {
    if (!entry) return;
    lineNo += 1;
    const id = typeof entry === 'string' ? entry : (entry.id ?? entry.number ?? entry.key ?? '');
    const qty = typeof entry === 'string' ? 1 : Math.max(1, Math.trunc(Number(entry.count ?? entry.qty ?? 1) || 1));
    const card = resolveCard(String(id), lookup);
    if (!card) {
      unknown.push({ line: lineNo, text: String(id), guesses: guessCards(String(id), lookup) });
      return;
    }
    items.push(makeItem(card, sec || sectionFor(card, format), qty));
  };

  if (Array.isArray(obj.leader)) obj.leader.forEach((e) => ingest(e, 'leader'));
  else if (obj.leader) ingest(obj.leader, 'leader');
  if (obj.secondLeader) ingest(obj.secondLeader, 'leader');
  if (Array.isArray(obj.base)) obj.base.forEach((e) => ingest(e, 'base'));
  else if (obj.base) ingest(obj.base, 'base');
  if (Array.isArray(obj.deck)) obj.deck.forEach((e) => ingest(e, 'main'));
  if (Array.isArray(obj.sideboard)) obj.sideboard.forEach((e) => ingest(e, 'side'));

  return {
    items: mergeItems(items),
    unknown,
    style: 'swudb',
    name: obj.metadata?.name || undefined,
  };
}

function parseDigimonTtsArray(arr, lookup, format) {
  const items = [];
  const unknown = [];
  for (let i = 0; i < arr.length; i += 1) {
    const raw = String(arr[i] ?? '').trim();
    if (!raw || raw.toLowerCase().startsWith('export')) continue;
    const card = resolveCard(raw, lookup);
    if (!card) {
      unknown.push({ line: i + 1, text: raw, guesses: guessCards(raw, lookup) });
      continue;
    }
    items.push(makeItem(card, sectionFor(card, format), 1));
  }
  return { items: mergeItems(items), unknown, style: 'tts' };
}

/**
 * Parse a decklist string in any supported format.
 */
export function parseDeckText(game, text, index) {
  const format = getFormatRules(game);
  const lookup = buildLookup(index);
  const rawText = String(text ?? '');
  const trimmed = rawText.trim();
  if (!trimmed) return { items: [], unknown: [], style: 'empty' };

  // JSON auto-detection (Digimon TTS array or SWUDB object).
  if (trimmed.startsWith('[') || trimmed.startsWith('{')) {
    try {
      const parsed = JSON.parse(trimmed);
      if (Array.isArray(parsed)) return parseDigimonTtsArray(parsed, lookup, format);
      if (parsed && typeof parsed === 'object' && ('deck' in parsed || 'leader' in parsed || 'base' in parsed)) {
        return parseSwudbJson(parsed, lookup, format);
      }
    } catch {
      // Fall through to line parser.
    }
  }

  // YDK auto-detection.
  if (/^#main\b|^#extra\b|^!side\b/m.test(trimmed)) {
    return parseYdk(trimmed, lookup, format);
  }

  const items = [];
  const unknown = [];
  const lines = rawText.split(/\r?\n/);
  let currentSection = 'main';
  let inExplicitHeading = false;
  let detectedStyle = 'standard';

  for (let i = 0; i < lines.length; i += 1) {
    const raw = lines[i].trim();
    if (!raw) continue;
    if (raw.startsWith('//') || raw.startsWith('#')) continue;

    // Inline labeled card: "Hero: Dash, Inventor Extraordinaire" or "Leader: Monkey D. Luffy"
    const inlineMatch = raw.match(/^([A-Za-zÀ-ÿ -]+):\s+(.+)$/);
    if (inlineMatch) {
      const sec = SECTION_HEADING_MAP.get(foldText(inlineMatch[1]));
      if (sec) {
        const rhs = inlineMatch[2].trim();
        // Pure count header like "Pokémon: 13".
        if (/^\d+$/.test(rhs)) {
          currentSection = sec;
          inExplicitHeading = true;
          continue;
        }
        const card = resolveCard(rhs, lookup);
        if (card) {
          items.push(makeItem(card, sec, 1));
          continue;
        }
        unknown.push({ line: i + 1, text: raw, guesses: guessCards(rhs, lookup) });
        continue;
      }
    }

    // Section heading line ("Deck", "Sideboard", "SIDEBOARD:", "Leader", "Egg", ...).
    const headingSec = resolveSectionFromHeading(raw);
    if (headingSec && !/^\d+\s*[xX]?\s+\S/.test(raw)) {
      currentSection = headingSec;
      inExplicitHeading = true;
      continue;
    }

    // Melee format: "1 | Han Solo | Audacious Smuggler"
    if (raw.includes('|')) {
      const parts = raw.split('|').map((p) => p.trim()).filter(Boolean);
      const qtyMatch = parts[0]?.match(/^(\d+)\s*[xX]?$/);
      if (qtyMatch && parts.length >= 2) {
        detectedStyle = 'melee';
        const qty = Math.max(1, Math.trunc(Number(qtyMatch[1]) || 1));
        const namePart = parts.slice(1).join(' - ');
        const card = resolveCard(namePart, lookup) || resolveCard(parts[1], lookup);
        if (!card) {
          unknown.push({ line: i + 1, text: raw, guesses: guessCards(namePart, lookup) });
          continue;
        }
        const sec = resolveCardSection(card, currentSection, inExplicitHeading, format);
        items.push(makeItem(card, sec, qty));
        continue;
      }
    }

    // Standard line: qty, optional x, then card name/number.
    const qtyLine = raw.match(/^(\d+)\s*(?:[xX]\s*|\s+)(.+)$/);
    let qty = 1;
    let body = raw;
    if (qtyLine) {
      qty = Math.max(1, Math.trunc(Number(qtyLine[1]) || 1));
      body = qtyLine[2].trim();
    } else if (/^[xX]\d+$/.test(raw)) {
      unknown.push({ line: i + 1, text: raw, guesses: [] });
      continue;
    }

    const card = resolveCard(body, lookup);
    if (!card) {
      unknown.push({ line: i + 1, text: raw, guesses: guessCards(body, lookup) });
      continue;
    }
    const sec = resolveCardSection(card, currentSection, inExplicitHeading, format);
    items.push(makeItem(card, sec, qty));
  }

  return { items: mergeItems(items), unknown, style: detectedStyle };
}

function itemPitchLabel(item, index) {
  const card = index?.byKey?.get(item.key) || item;
  const p = String(card?.stats?.pitch ?? item?.pitch ?? '').trim().toLowerCase();
  if (p === '1' || p === 'r' || p === 'red') return 'red';
  if (p === '2' || p === 'y' || p === 'yellow') return 'yellow';
  if (p === '3' || p === 'b' || p === 'blue') return 'blue';
  return '';
}

function itemPokemonGroup(item, index) {
  const card = index?.byKey?.get(item.key) || item;
  const kind = String(card?.kind || '').toLowerCase();
  if (kind.includes('energy')) return 'energy';
  if (kind.includes('trainer') || kind.includes('supporter') || kind.includes('item') || kind.includes('stadium') || kind.includes('tool')) {
    return 'trainer';
  }
  return 'pokemon';
}

function sectionOrder(format) {
  const keys = (format?.sections || []).map((s) => s.key);
  if (!keys.includes('bench')) keys.push('bench');
  return keys;
}

function groupBySection(deck, format) {
  const map = new Map();
  for (const item of Array.isArray(deck?.items) ? deck.items : []) {
    const qty = Math.max(0, Math.trunc(Number(item?.qty) || 0));
    if (!qty) continue;
    const sec = String(item?.section || 'main').toLowerCase();
    if (!map.has(sec)) map.set(sec, []);
    map.get(sec).push({ ...item, qty });
  }
  const ordered = [];
  for (const key of sectionOrder(format)) {
    if (map.has(key)) {
      ordered.push([key, map.get(key)]);
      map.delete(key);
    }
  }
  for (const [key, list] of map.entries()) ordered.push([key, list]);
  return ordered;
}

function formatPokemonLimitless(deck, index) {
  const groups = { pokemon: [], trainer: [], energy: [] };
  for (const item of Array.isArray(deck?.items) ? deck.items : []) {
    const qty = Math.max(0, Math.trunc(Number(item?.qty) || 0));
    if (!qty) continue;
    const g = itemPokemonGroup(item, index);
    groups[g].push({ ...item, qty });
  }
  const out = [];
  const meta = [
    ['pokemon', 'Pokémon'],
    ['trainer', 'Trainer'],
    ['energy', 'Energy'],
  ];
  for (const [key, label] of meta) {
    const list = groups[key];
    if (!list.length) continue;
    const count = list.reduce((s, r) => s + r.qty, 0);
    if (out.length) out.push('');
    out.push(`${label}: ${count}`);
    for (const r of list) {
      const card = index?.byKey?.get(r.key) || null;
      const setCode = String(card?.stats?.setCode || r.set || '').trim();
      const num = String(r.number || '').trim();
      const parts = [r.qty, r.name];
      if (setCode && num && !num.toUpperCase().startsWith(setCode.toUpperCase()) && !/\s/.test(setCode)) {
        parts.push(setCode);
      }
      if (num) parts.push(num);
      out.push(parts.filter(Boolean).join(' '));
    }
  }
  return out.join('\n');
}

function formatMagicArena(deck) {
  const main = [];
  const side = [];
  const commanders = [];
  for (const item of Array.isArray(deck?.items) ? deck.items : []) {
    const qty = Math.max(0, Math.trunc(Number(item?.qty) || 0));
    if (!qty) continue;
    const sec = String(item?.section || 'main').toLowerCase();
    if (sec === 'side' || sec === 'sideboard') side.push({ ...item, qty });
    else if (sec === 'commander') commanders.push({ ...item, qty });
    else main.push({ ...item, qty });
  }
  const blocks = [];
  if (commanders.length) {
    blocks.push(['Commander', ...commanders.map((r) => `${r.qty} ${r.name}`)].join('\n'));
  }
  if (main.length) {
    blocks.push(['Deck', ...main.map((r) => `${r.qty} ${r.name}`)].join('\n'));
  }
  if (side.length) {
    blocks.push(['Sideboard', ...side.map((r) => `${r.qty} ${r.name}`)].join('\n'));
  }
  return blocks.join('\n\n');
}

function formatFab(deck, index) {
  const out = [];
  const heroes = [];
  const main = [];
  for (const item of Array.isArray(deck?.items) ? deck.items : []) {
    const qty = Math.max(0, Math.trunc(Number(item?.qty) || 0));
    if (!qty) continue;
    if (String(item?.section || '').toLowerCase() === 'hero') heroes.push({ ...item, qty });
    else main.push({ ...item, qty });
  }
  for (const h of heroes) out.push(`Hero: ${h.name}`);
  if (heroes.length && main.length) out.push('');
  for (const r of main) {
    const pitch = itemPitchLabel(r, index);
    const hasPitch = /\((red|yellow|blue)\)\s*$/i.test(r.name);
    const suffix = pitch && !hasPitch ? ` (${pitch})` : '';
    out.push(`${r.qty}x ${r.name}${suffix}`);
  }
  return out.join('\n');
}

function formatSwudb(deck) {
  const out = {
    metadata: { name: deck?.name || 'Deck' },
    leader: null,
    base: null,
    deck: [],
    sideboard: [],
  };
  const leaders = [];
  for (const item of Array.isArray(deck?.items) ? deck.items : []) {
    const qty = Math.max(0, Math.trunc(Number(item?.qty) || 0));
    if (!qty) continue;
    const id = formatNumberToken(item.number || item.key);
    const sec = String(item?.section || 'main').toLowerCase();
    if (sec === 'leader') leaders.push({ id, count: qty });
    else if (sec === 'base') out.base = { id, count: qty };
    else if (sec === 'side' || sec === 'sideboard') out.sideboard.push({ id, count: qty });
    else out.deck.push({ id, count: qty });
  }
  if (leaders.length === 1) out.leader = leaders[0];
  else if (leaders.length > 1) out.leader = leaders;
  if (!out.sideboard.length) delete out.sideboard;
  return JSON.stringify(out, null, 2);
}

function formatMelee(deck, format) {
  const sections = groupBySection(deck, format);
  const blocks = [];
  for (const [sec, list] of sections) {
    const lines = [SECTION_LABELS[sec] || sec];
    for (const r of list) {
      const parts = r.name.split(/\s+-\s+/);
      if (parts.length >= 2) {
        lines.push(`${r.qty} | ${parts[0]} | ${parts.slice(1).join(' - ')}`);
      } else {
        lines.push(`${r.qty} | ${r.name}`);
      }
    }
    blocks.push(lines.join('\n'));
  }
  return blocks.join('\n\n');
}

function formatYdk(deck, index) {
  const main = [];
  const extra = [];
  const side = [];
  for (const item of Array.isArray(deck?.items) ? deck.items : []) {
    const qty = Math.max(0, Math.trunc(Number(item?.qty) || 0));
    if (!qty) continue;
    const card = index?.byKey?.get(item.key) || null;
    const id = String(card?.stats?.passcode ?? card?.cardId ?? item.cardId ?? item.number ?? item.key);
    const sec = String(item?.section || 'main').toLowerCase();
    const target = sec === 'extra' ? extra : (sec === 'side' || sec === 'sideboard' ? side : main);
    for (let i = 0; i < qty; i += 1) target.push(id);
  }
  return ['#main', ...main, '#extra', ...extra, '!side', ...side].join('\n');
}

/**
 * Format a deck in the requested text or JSON style.
 */
export function formatDeckText(game, deck, style, index) {
  const gameId = String(game || deck?.game || '').trim().toLowerCase();
  const format = getFormatRules(gameId, deck?.format);
  const chosen = style || textStyles(gameId)[0].id;

  if (gameId === 'pokemon' && chosen === 'limitless') return formatPokemonLimitless(deck, index);
  if (gameId === 'magic' && chosen === 'arena') return formatMagicArena(deck);
  if (gameId === 'flesh_and_blood' && chosen === 'fabrary') return formatFab(deck, index);
  if (chosen === 'swudb') return formatSwudb(deck);
  if (chosen === 'melee') return formatMelee(deck, format);
  if (chosen === 'ydk') return formatYdk(deck, index);

  if (chosen === 'tts') {
    const arr = [];
    for (const item of Array.isArray(deck?.items) ? deck.items : []) {
      const qty = Math.max(0, Math.trunc(Number(item?.qty) || 0));
      const code = formatNumberToken(item.number || item.key);
      for (let i = 0; i < qty; i += 1) arr.push(code);
    }
    return JSON.stringify(arr);
  }

  if (chosen === 'compact' && (gameId === 'one_piece' || gameId === 'dragon_ball_super')) {
    const out = [];
    for (const item of Array.isArray(deck?.items) ? deck.items : []) {
      const qty = Math.max(0, Math.trunc(Number(item?.qty) || 0));
      if (!qty) continue;
      out.push(`${qty}x${formatNumberToken(item.number || item.key)}`);
    }
    return out.join('\n');
  }

  if (chosen === 'full' && (gameId === 'one_piece' || gameId === 'dragon_ball_super')) {
    const out = [];
    for (const item of Array.isArray(deck?.items) ? deck.items : []) {
      const qty = Math.max(0, Math.trunc(Number(item?.qty) || 0));
      if (!qty) continue;
      const num = formatNumberToken(item.number || item.key);
      out.push(`${qty} ${num} ${item.name}`.trim());
    }
    return out.join('\n');
  }

  if (gameId === 'gundam') {
    const sections = groupBySection(deck, format);
    const singleMain = sections.length === 1 && sections[0][0] === 'main';
    const blocks = [];
    for (const [sec, list] of sections) {
      const lines = singleMain ? [] : [SECTION_LABELS[sec] || sec];
      for (const r of list) {
        lines.push(`${r.qty} x ${formatNumberToken(r.number || r.key)}`);
      }
      blocks.push(lines.join('\n'));
    }
    return blocks.join('\n\n');
  }

  if (gameId === 'lorcana') {
    const out = [];
    for (const item of Array.isArray(deck?.items) ? deck.items : []) {
      const qty = Math.max(0, Math.trunc(Number(item?.qty) || 0));
      if (!qty) continue;
      out.push(`${qty} ${item.name}`.trim());
    }
    return out.join('\n');
  }

  // Default: `4 Name NUMBER` under section headings (digimon, riftbound, yugioh standard, etc.).
  const sections = groupBySection(deck, format);
  const omitHeading = sections.length === 1 && sections[0][0] === 'main' && gameId === 'digimon';
  const blocks = [];
  for (const [sec, list] of sections) {
    const lines = omitHeading ? [] : [SECTION_LABELS[sec] || sec];
    for (const r of list) {
      if (gameId === 'riftbound') {
        lines.push(`${r.qty} ${r.name}`.trim());
      } else {
        const num = formatNumberToken(r.number || '');
        lines.push([r.qty, r.name, num].filter(Boolean).join(' '));
      }
    }
    blocks.push(lines.join('\n'));
  }
  return blocks.join('\n\n');
}
