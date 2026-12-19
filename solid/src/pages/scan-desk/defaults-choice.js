/**
 * "Remember this choice": the scope a seller picked in Scan Desk's
 * "Change batch defaults?" question, kept in this browser so the next defaults
 * change skips the modal and goes straight to that scope. Pure: the
 * localStorage text goes in and out.
 */

/** localStorage key of the remembered scope. */
export const DEFAULTS_CHOICE_STORAGE = 'pokoin.scan.defaults.choice';

/** The scopes the modal offers: new cards only, or every card in the batch. */
export const VALID_DEFAULTS_CHOICES = new Set(['new_only', 'all']);

/** The remembered scope, `''` when nothing valid is stored or storage is blocked. */
export function loadRememberedDefaultsChoice(storage = globalThis.localStorage) {
  try {
    const stored = storage?.getItem(DEFAULTS_CHOICE_STORAGE);
    return VALID_DEFAULTS_CHOICES.has(stored) ? stored : '';
  } catch (_) {
    return '';
  }
}

/** Remember a scope; an empty or unknown choice clears the stored key. */
export function saveRememberedDefaultsChoice(choice, storage = globalThis.localStorage) {
  try {
    if (choice && VALID_DEFAULTS_CHOICES.has(choice)) {
      storage?.setItem(DEFAULTS_CHOICE_STORAGE, choice);
    } else if (choice == null || choice === '') {
      storage?.removeItem(DEFAULTS_CHOICE_STORAGE);
    }
  } catch (_) {
    /* a blocked store only means the desk asks about defaults again */
  }
}

/** The label of a remembered scope; `''` for nothing remembered. */
export function defaultsChoiceLabel(choice) {
  if (choice === 'new_only') return 'New cards only';
  if (choice === 'all') return 'All cards';
  return '';
}