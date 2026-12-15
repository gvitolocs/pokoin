//! Storage-box slots (`box·stack·position`) for a seller's stock.
//!
//! One server-side source for "where does the next card go in this box". A box
//! is physical, so every listing that still holds a card there counts: every
//! TCG (a Battle Spirits Saga card sits in the same box as the Pokémon ones),
//! and active, paused or inactive (scan-submitted, not yet purchasable) rows.
//! The web clients used to compute this from `/api/marketplace-listings`,
//! which is scoped to the host's game, capped at 1,000 rows by price, and was
//! then filtered to active/paused, so the cursor skipped other games' cards.

use std::collections::HashMap;

/// Statuses whose card still sits in its box (`sold_out` left it).
pub const SLOT_STATUSES: [&str; 3] = ["active", "paused", "inactive"];

/// One located listing, newest first in the slice the callers pass.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlotRow {
    pub id: String,
    pub location: String,
    /// `created_at` in epoch ms; `None` sorts first (oldest).
    pub created_ms: Option<i64>,
}

/// Where the next card goes: `stack`/`start_position` for `stack_size`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub stack: i64,
    pub start_position: i64,
    pub stack_size: i64,
}

impl Cursor {
    /// The `·stack` (size 1) or `·stack·position` suffix after the box name.
    pub fn suffix(&self) -> String {
        if self.stack_size <= 1 {
            format!("·{}", self.stack)
        } else {
            format!("·{}·{}", self.stack, self.start_position)
        }
    }
}

const MAX_STACK: i64 = 9999;

fn is_sep(ch: char) -> bool {
    ch == '·' || ch == '•'
}

/// JS `parseInt`: leading digits, `None` unless positive.
fn leading_int(part: &str) -> Option<i64> {
    let digits: String = part.trim_start().chars().take_while(char::is_ascii_digit).collect();
    digits.parse::<i64>().ok().filter(|n| *n > 0)
}

/// `parseListingLocation`: the box and where the slot starts.
pub fn parse_location(raw: &str) -> (String, Option<i64>, Option<i64>) {
    let text = raw.trim();
    let Some(sep) = text.find(is_sep) else {
        return (text.to_string(), None, None);
    };
    let box_name = text[..sep].trim().to_string();
    let sep_len = text[sep..].chars().next().map_or(1, char::len_utf8);
    let tail = &text[sep + sep_len..];
    let numbers: Vec<i64> = tail.split(is_sep).filter_map(leading_int).collect();
    (box_name, numbers.first().copied(), numbers.get(1).copied())
}

/// Case-insensitive box key (a hand-typed box matches across casing).
pub fn box_key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The box a stored location belongs to.
pub fn listing_box(raw: &str) -> String {
    parse_location(raw).0
}

fn numbers(text: &str) -> Vec<i64> {
    text.split(|ch: char| !ch.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse().ok())
        .collect()
}

/// `listingSlotEnd`: `box·3·5-9` ends at 3·9, `box·3·5–9·2` at 9·2,
/// `box·7-9` at stack 9 (no position).
pub fn slot_end(raw: &str) -> (String, Option<i64>, Option<i64>) {
    let (box_name, stack, position) = parse_location(raw);
    if stack.is_none() {
        return (box_name, None, None);
    }
    let text = raw.trim();
    let sep = text.find(is_sep).unwrap_or(0);
    let tail: String = text[sep..].chars().skip(1).filter(|ch| !ch.is_whitespace()).collect();
    let shape: String = tail
        .chars()
        .map(|ch| match ch {
            '0'..='9' => 'N',
            '·' | '•' => '.',
            '–' | '—' => '~',
            other => other,
        })
        .collect::<String>();
    // Collapse digit runs so the shape reads `N.N~N.N`, `N.N-N`, `N-N`.
    let mut compact = String::new();
    for ch in shape.chars() {
        if ch == 'N' && compact.ends_with('N') {
            continue;
        }
        compact.push(ch);
    }
    let n = numbers(&tail);
    match compact.as_str() {
        "N.N~N.N" if n.len() == 4 => (box_name, Some(n[2]), Some(n[3])),
        "N.N-N" if n.len() == 3 => (box_name, Some(n[0]), Some(n[2])),
        "N-N" | "N~N" if n.len() == 2 => (box_name, Some(n[1]), None),
        _ => (box_name, stack, position),
    }
}

fn index_to_stack_pos(index: i64, size: i64) -> (i64, i64) {
    let size = size.max(1);
    let i = index.max(1);
    if size == 1 {
        return (i, 1);
    }
    ((i - 1) / size + 1, (i - 1) % size + 1)
}

fn stack_pos_to_index(stack: i64, position: i64, size: i64) -> i64 {
    let size = size.max(1);
    let s = stack.max(1);
    let p = position.max(1);
    if size == 1 {
        return s.max(p.min(MAX_STACK));
    }
    (s - 1) * size + p.min(size)
}

fn in_box<'a>(rows: &'a [SlotRow], wanted: &'a str) -> impl Iterator<Item = &'a SlotRow> + 'a {
    rows.iter().filter(move |row| {
        let name = listing_box(&row.location);
        !name.is_empty() && box_key(&name) == wanted
    })
}

/// `lastOccupiedIndex`: last absolute slot a box holds (0 = empty).
fn last_occupied_index(rows: &[SlotRow], wanted: &str, size: i64) -> i64 {
    let size = size.max(1);
    let mut max = 0;
    for row in in_box(rows, wanted) {
        let (_, stack, position) = slot_end(&row.location);
        let Some(stack) = stack else { continue };
        let abs = if size == 1 {
            stack
        } else {
            match position {
                None => stack * size,
                Some(position) => stack_pos_to_index(stack, position.min(size), size),
            }
        };
        max = max.max(abs);
    }
    max
}

/// `continueBoxCursor`: the slot after the last card added to the box (same
/// timestamp: the higher position). A size-1 request adopts the fullest
/// earlier stack as the divider size; a position past the divider opens the
/// next stack. Flat `box·7` locations walk past the highest stack.
pub fn continue_cursor(rows: &[SlotRow], box_name: &str, stack_size: i64) -> Option<Cursor> {
    let configured = stack_size.max(1);
    let wanted = box_key(box_name);
    let mut positioned: Vec<(&SlotRow, i64, i64)> = vec![];
    let mut pos_by_stack: HashMap<i64, i64> = HashMap::new();
    for row in in_box(rows, &wanted) {
        let (_, stack, position) = slot_end(&row.location);
        let (Some(stack), Some(position)) = (stack, position) else { continue };
        positioned.push((row, stack, position));
        let max = pos_by_stack.entry(stack).or_insert(0);
        *max = (*max).max(position);
    }
    if positioned.is_empty() {
        let last = last_occupied_index(rows, &wanted, configured);
        if last == 0 {
            return None;
        }
        let (stack, position) = index_to_stack_pos((MAX_STACK * configured).min(last + 1), configured);
        return Some(Cursor { stack, start_position: position, stack_size: configured });
    }
    let open_stack = pos_by_stack.keys().copied().max().unwrap_or(0);
    let earlier_max = pos_by_stack
        .iter()
        .filter(|(stack, _)| **stack != open_stack)
        .map(|(_, position)| *position)
        .max()
        .unwrap_or(0);
    let size = if configured == 1 && earlier_max > 1 { earlier_max } else { configured };
    positioned.sort_by(|a, b| {
        a.0.created_ms
            .unwrap_or(-1)
            .cmp(&b.0.created_ms.unwrap_or(-1))
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
            .then_with(|| a.0.id.cmp(&b.0.id))
    });
    let (_, last_stack, last_position) = positioned[positioned.len() - 1];
    let mut stack = last_stack;
    let mut start = last_position + 1;
    if size > 1 && start > size {
        stack += 1;
        start = 1;
    }
    Some(Cursor { stack, start_position: start, stack_size: size })
}

/// What a box holds stack by stack: stack number → highest position taken
/// there. A location that spills into a later stack fills the stacks it passes
/// through, and one without a position (`box·7`, `box·7-9`) names whole stacks.
fn stack_tops(rows: &[SlotRow], wanted: &str, size: i64) -> HashMap<i64, i64> {
    let size = size.max(1);
    let mut tops: HashMap<i64, i64> = HashMap::new();
    for row in in_box(rows, wanted) {
        let (_, start_stack, _) = parse_location(&row.location);
        let (_, end_stack, end_position) = slot_end(&row.location);
        let (Some(start_stack), Some(end_stack)) = (start_stack, end_stack) else {
            continue;
        };
        let from = start_stack.clamp(1, MAX_STACK);
        let to = end_stack.clamp(1, MAX_STACK).max(from);
        let end_top = end_position.map_or(size, |position| size.min(position.max(1)));
        for stack in from..=to {
            let top = if stack < to { size } else { end_top };
            let entry = tops.entry(stack).or_insert(0);
            if top > *entry {
                *entry = top;
            }
        }
    }
    tops
}

/// `nextFreeStackPosition` (market/src/scan-model.js): the first stack at or
/// after `from_stack` with a free position, and that position — one after the
/// highest position already taken there. A stack whose top reaches `size` is
/// full, so the cursor walks on (41 → 42 → …) instead of restarting a stack at
/// position 1 behind the cards already in it. Stops at stack 9999.
fn free_position(tops: &HashMap<i64, i64>, size: i64, from_stack: i64) -> Cursor {
    let size = size.max(1);
    for stack in from_stack.clamp(1, MAX_STACK)..=MAX_STACK {
        let top = tops.get(&stack).copied().unwrap_or(0);
        if top < size {
            return Cursor {
                stack,
                start_position: top + 1,
                stack_size: size,
            };
        }
    }
    Cursor {
        stack: MAX_STACK,
        start_position: size,
        stack_size: size,
    }
}

/// The next slot of a box: the stack the continue cursor names, moved to the
/// first stack at or after it that still has room and one past the highest
/// position that stack holds.
pub fn next_slot(rows: &[SlotRow], box_name: &str, stack_size: i64) -> Option<Cursor> {
    let cursor = continue_cursor(rows, box_name, stack_size)?;
    let size = cursor.stack_size.max(1);
    // The candidate as an absolute slot first: "cards per stack 1" keeps its
    // next position in the `stack` number, so `(1·5)` means divider 5.
    let index = stack_pos_to_index(cursor.stack, cursor.start_position, size);
    let (from_stack, _) = index_to_stack_pos(index, size);
    let tops = stack_tops(rows, &box_key(box_name), size);
    Some(free_position(&tops, size, from_stack))
}

/// One box of a seller: display name (casing of its newest row), how many
/// located rows it holds, and the next free slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoxSlots {
    pub name: String,
    pub rows: usize,
    pub next: Option<Cursor>,
}

/// Boxes newest-first (`rows` must be newest-first), each with its next slot.
pub fn boxes(rows: &[SlotRow], stack_size: i64) -> Vec<BoxSlots> {
    let mut order: Vec<(String, String)> = vec![];
    let mut counts: HashMap<String, usize> = HashMap::new();
    for row in rows {
        let name = listing_box(&row.location);
        if name.is_empty() {
            continue;
        }
        let key = box_key(&name);
        let count = counts.entry(key.clone()).or_insert(0);
        if *count == 0 {
            order.push((key, name));
        }
        *count += 1;
    }
    order
        .into_iter()
        .map(|(key, name)| BoxSlots {
            rows: counts.get(&key).copied().unwrap_or(0),
            next: next_slot(rows, &name, stack_size),
            name,
        })
        .collect()
}
