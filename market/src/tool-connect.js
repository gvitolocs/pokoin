/**
 * The rules of `/app/connect`, the page where a person says yes to a tool on their own computer: what the ask may carry,
 * how long, and the code that survives the trip to `/auth`. No DOM here: the page hands over the store and the clock, so
 * every one of these is checkable on its own.
 */

import { codeFromHash } from './device-sign-in.js';

/** One key, so a second tool asking cannot read the first one's code. */
export const CODE_KEY = 'pokoin.toolConnectCode';

/** Longer than this the code has run out anyway, and the link in the terminal is the one to follow. */
export const CODE_KEEP_MS = 5 * 60 * 1000;

export const DAY_CHOICES = [30, 90, 180];

/** `pokoin login` asks for 90 days when it is not told otherwise. */
export const DEFAULT_DAYS = 90;

/** The code of this visit, until the person is back from `/auth`. Never throws: private mode has no session store. */
export function keepCode(storage, code, at = Date.now()) {
  if (!code || !storage) return false;
  try {
    storage.setItem(CODE_KEY, JSON.stringify({ code, at }));
    return true;
  } catch (_) {
    return false;
  }
}

/** The kept code, taken out of the store with this reading; '' when there is none or it was kept too long. */
export function takeCode(storage, at = Date.now()) {
  let raw = null;
  try {
    raw = storage?.getItem(CODE_KEY);
    storage?.removeItem(CODE_KEY);
  } catch (_) {
    return '';
  }
  let kept = null;
  try {
    kept = JSON.parse(raw);
  } catch (_) {
    return '';
  }
  const code = codeFromHash(kept?.code);
  const age = at - Number(kept?.at);
  return code && age >= 0 && age <= CODE_KEEP_MS ? code : '';
}

/** Once the ask is answered the kept code is of no use to anybody. */
export function dropCode(storage) {
  try {
    storage?.removeItem(CODE_KEY);
  } catch (_) {
    // private mode keeps nothing anyway
  }
}

/** What the person may choose: selling is offered only when the tool asked for it. */
export function accessChoices(asked) {
  return asked === 'sell' ? ['read', 'sell'] : ['read'];
}

/** The choice the page opens on, and the only one a read-only ask can ever send. */
export function lowerAccess(asked, chosen) {
  return asked === 'sell' && chosen === 'sell' ? 'sell' : 'read';
}

/** The lengths on offer: the standing ones that fit what was asked, or the asked length itself when none of them do. */
export function dayChoices(askedDays) {
  const asked = Math.trunc(Number(askedDays)) || DEFAULT_DAYS;
  const fits = DAY_CHOICES.filter((days) => days <= asked);
  return fits.length ? fits : [asked];
}

/** How long the page opens on: as long as the tool asked for, never longer. */
export function askedDays(askedDays) {
  const fits = dayChoices(askedDays);
  return fits[fits.length - 1];
}

/** Who asks: the CLI names its own machine, another tool is named by what it is. */
export function askerName({ client = '', label = '' } = {}) {
  const said = String(label || '').trim().slice(0, 40);
  if (String(client).toLowerCase() !== 'pokoin-cli') return said || 'A tool';
  // A label that already names the program is the better sentence; otherwise it is the machine it runs on.
  if (!said) return 'Pokoin CLI';
  return /cli/.test(said.toLowerCase()) ? said : `Pokoin CLI on ${said}`;
}

/**
 * What a tool token says on the API-tokens panel: `null` for a token that is not one, since the tokens that came before
 * this have no access of their own to name.
 */
export function grantNote(grant) {
  const access = grant?.access === 'sell' ? 'can sell' : grant?.access === 'read' ? 'looks only' : '';
  if (!access) return null;
  const until = new Date(grant?.expiresAt);
  return {
    access,
    until: Number.isNaN(until.getTime())
      ? ''
      : until.toLocaleDateString(undefined, { day: 'numeric', month: 'short' }),
  };
}
