import { timestampMs } from './chat-format.js';

/**
 * The words that answer "when was this person last here", in the reader's own
 * time zone and on a 24-hour clock. The server decides who is online and rounds
 * the instant down to the minute; this only says it, and says nothing at all
 * when the answer is not known, not shared, or not a person.
 */

const DAY_MS = 86_400_000;

const dayFormatters = new Map();
const monthFormatters = new Map();

function dayFormatter(timeZone) {
  const key = timeZone || 'local';
  let formatter = dayFormatters.get(key);
  if (!formatter) {
    formatter = new Intl.DateTimeFormat('en-US', {
      timeZone: timeZone || undefined,
      year: 'numeric',
      month: '2-digit',
      day: '2-digit',
      hour: '2-digit',
      minute: '2-digit',
      hourCycle: 'h23',
    });
    dayFormatters.set(key, formatter);
  }
  return formatter;
}

function monthFormatter(timeZone) {
  const key = timeZone || 'local';
  let formatter = monthFormatters.get(key);
  if (!formatter) {
    formatter = new Intl.DateTimeFormat('en-US', {
      timeZone: timeZone || undefined,
      month: 'long',
    });
    monthFormatters.set(key, formatter);
  }
  return formatter;
}

/** The calendar day and the wall clock of one instant, as the reader sees them. */
function dayOf(ms, timeZone) {
  const parts = {};
  for (const part of dayFormatter(timeZone).formatToParts(new Date(ms))) {
    if (part.type !== 'literal') parts[part.type] = part.value;
  }
  return {
    year: Number(parts.year),
    month: Number(parts.month),
    day: Number(parts.day),
    hour: Number(parts.hour),
    minute: Number(parts.minute),
  };
}

/** A whole-day number in the reader's zone, so a comparison is a calendar day and not 24 hours. */
function dayNumber(day) {
  return Math.round(Date.UTC(day.year, day.month - 1, day.day) / DAY_MS);
}

function pad(value) {
  return String(value).padStart(2, '0');
}

/** The green dot is the whole answer in a list of conversations. */
export function isOnlineNow(presence) {
  return presence?.online === true;
}

/**
 * One line under a name: `online`, `last seen today at 14:05`,
 * `last seen yesterday at 21:40`, `last seen 12 December`, the year added when
 * it is not this year, and empty when nothing may be said.
 */
export function presenceLine(presence, { now = Date.now(), timeZone = '' } = {}) {
  const seenMs = timestampMs(presence?.lastSeenAt);
  if (!seenMs) return '';
  if (isOnlineNow(presence)) return 'online';
  const seen = dayOf(seenMs, timeZone);
  const today = dayOf(timestampMs(now) || Date.now(), timeZone);
  const clock = `${pad(seen.hour)}:${pad(seen.minute)}`;
  const ago = dayNumber(today) - dayNumber(seen);
  if (ago <= 0) return `last seen today at ${clock}`;
  if (ago === 1) return `last seen yesterday at ${clock}`;
  const month = monthFormatter(timeZone).format(new Date(seenMs));
  const year = seen.year === today.year ? '' : ` ${seen.year}`;
  return `last seen ${seen.day} ${month}${year}`;
}
