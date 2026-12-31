/**
 * CardTrader Zero box grouping and batch/undo planning. Pure helpers shared by
 * the picking UI and its tests.
 */

import {
  lineKeyOf,
  lineLocation,
  lineQuantity,
  pickTaken,
  sortByPtOrder,
  zeroGameLabel,
} from './zero-pick.js';

const cleanText = (value) => String(value ?? '').trim();
const LOCATION_SEP = /[·•]/;

/** Words (whitespace separated) that every non-empty box starts with, plus each name without them. */
export function splitBoxPrefix(boxes = []) {
  const original = (Array.isArray(boxes) ? boxes : []).map(cleanText);
  const nonEmpty = original.filter(Boolean);
  if (new Set(nonEmpty).size < 2) return { prefix: '', names: original };
  const words = nonEmpty.map((box) => box.split(/\s+/));
  let common = [...words[0]];
  for (const tokens of words.slice(1)) {
    let at = 0;
    while (at < common.length && at < tokens.length && common[at] === tokens[at]) at += 1;
    common = common.slice(0, at);
  }
  const minWords = Math.min(...words.map((tokens) => tokens.length));
  if (!common.length || common.length >= minWords) {
    return { prefix: '', names: original };
  }
  const prefix = common.join(' ');
  const names = original.map((box) => {
    if (!box) return '';
    const tokens = box.split(/\s+/);
    if (!common.every((word, index) => tokens[index] === word)) return box;
    return tokens.slice(common.length).join(' ');
  });
  return { prefix, names };
}

/**
 * Group picking lines already in the seller's sort. `box` groups by game and
 * box, keeping the order of each group's first line; `flat` makes one group
 * with every line in order.
 */
export function boxGroups(lines = [], options = {}) {
  const list = Array.isArray(lines) ? lines : [];
  const mode = options?.mode === 'flat' ? 'flat' : 'box';
  if (mode === 'flat') {
    if (!list.length) return [];
    return [{
      key: 'flat',
      game: '',
      gameLabel: '',
      box: '',
      name: '',
      prefix: '',
      flat: true,
      lines: list.map((line, index) => ({
        line,
        place: index + 1,
        position: String(lineLocation(line) || ''),
      })),
      units: list.reduce((sum, line) => sum + lineQuantity(line), 0),
    }];
  }

  const groups = [];
  const byKey = new Map();
  list.forEach((line, index) => {
    const game = String(line?.game || '');
    const location = cleanText(lineLocation(line));
    const sep = location.search(LOCATION_SEP);
    const locationBox = sep >= 0 ? location.slice(0, sep).trim() : location;
    const slotBox = cleanText(line?.slot?.box);
    const box = slotBox || locationBox;
    const position = sep >= 0 ? location.slice(sep + 1).trim() : '';
    const key = `box:${game}:${box}`;
    let group = byKey.get(key);
    if (!group) {
      group = {
        key,
        game,
        gameLabel: zeroGameLabel(game),
        box,
        name: '',
        prefix: '',
        flat: false,
        lines: [],
        units: 0,
      };
      byKey.set(key, group);
      groups.push(group);
    }
    group.lines.push({ line, place: index + 1, position });
    group.units += lineQuantity(line);
  });

  const boxes = [...new Set(groups.map((group) => group.box).filter(Boolean))];
  const { prefix, names } = splitBoxPrefix(boxes);
  const nameByBox = new Map(boxes.map((box, index) => [box, names[index]]));
  for (const group of groups) {
    if (!group.box) continue;
    group.prefix = prefix;
    group.name = nameByBox.get(group.box) ?? group.box;
  }
  return groups;
}

/** Units still to pick in one group. */
export function openUnits(group, isDone = () => false) {
  let units = 0;
  for (const entry of group?.lines || []) {
    const line = entry?.line ?? entry;
    if (!isDone(line)) units += lineQuantity(line);
  }
  return units;
}

/** A non-empty group whose every line is done. */
export function isGroupDone(group, isDone = () => false) {
  const entries = group?.lines || [];
  if (!entries.length) return false;
  return entries.every((entry) => isDone(entry?.line ?? entry));
}

/** Lines a batch pick may touch: not done, not being saved, and their own box not taken. */
export function pickableLines(lines = [], { isDone = () => false, isBusy = () => false } = {}) {
  return lines.filter((line) => !isDone(line) && !isBusy(line) && !pickTaken(line) && !line?.ownTaken);
}

/**
 * Which lines an undo entry `{ keys, direction }` may still reverse, with the
 * action to run. Lines that are gone, being saved, or no longer in the state
 * the entry left them in are skipped.
 */
export function undoPlan(entry, lines = [], { pickOf, isBusy = () => false } = {}) {
  const action = entry?.direction === 'undo' ? 'pick' : 'undo';
  const byKey = new Map(lines.map((line) => [lineKeyOf(line), line]));
  return [...new Set(entry?.keys || [])]
    .map((key) => byKey.get(key))
    .filter((line) => {
      if (!line || isBusy(line)) return false;
      const { picked } = pickOf(line);
      return action === 'undo'
        ? picked >= lineQuantity(line)
        : picked === 0 && !pickTaken(line) && !line.ownTaken;
    })
    .map((line) => ({ line, action }));
}

/** Copies in one group, picked or not. */
export function groupUnits(group) {
  return (group?.lines || []).reduce((sum, entry) => sum + lineQuantity(entry.line), 0);
}

/** How a group is named: large in its panel, short in the list of boxes, and the part all boxes share above it. */
export function boxTitle(group) {
  if (group?.flat) return { name: 'All cards', short: 'All cards', over: '' };
  if (!group?.box) return { name: 'No box', short: 'No box', over: '' };
  return group.prefix
    ? { name: `Box ${group.name}`, short: group.name, over: group.prefix }
    : { name: group.box, short: group.box, over: '' };
}

/** The quick sorts of the page head; `box` is the seller's saved order. */
export const QUICK_SORTS = [
  { id: 'box', label: 'Game, then box' },
  { id: 'pt', label: 'Power Tools order' },
  { id: 'name', label: 'Name A–Z' },
  { id: 'price', label: 'Highest price' },
];

/** `lines` in one of the quick sorts; `lines` already are in the seller's own order. */
export function quickSort(lines, sort) {
  if (sort === 'pt') return sortByPtOrder(lines);
  if (sort === 'name') return [...lines].sort((a, b) => String(a.name || '').localeCompare(String(b.name || '')));
  if (sort === 'price') return [...lines].sort((a, b) => (Number(b.lineCents) || 0) - (Number(a.lineCents) || 0));
  return lines;
}
