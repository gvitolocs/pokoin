import assert from 'node:assert/strict';
import test from 'node:test';

import {
  DEFAULTS_CHOICE_STORAGE,
  defaultsChoiceLabel,
  loadRememberedDefaultsChoice,
  saveRememberedDefaultsChoice,
  VALID_DEFAULTS_CHOICES,
} from './defaults-choice.js';

const memoryStorage = (seed = {}) => {
  const data = { ...seed };
  return {
    data,
    getItem: (key) => (Object.prototype.hasOwnProperty.call(data, key) ? data[key] : null),
    setItem: (key, value) => {
      data[key] = String(value);
    },
    removeItem: (key) => {
      delete data[key];
    },
  };
};

const blockedStorage = () => ({
  getItem() {
    throw new Error('localStorage is blocked');
  },
  setItem() {
    throw new Error('localStorage is blocked');
  },
  removeItem() {
    throw new Error('localStorage is blocked');
  },
});

test('the remembered scope offers exactly the two modal choices', () => {
  assert.equal(DEFAULTS_CHOICE_STORAGE, 'pokoin.scan.defaults.choice');
  assert.deepEqual([...VALID_DEFAULTS_CHOICES], ['new_only', 'all']);
});

test('loadRememberedDefaultsChoice answers the stored scope, and nothing when empty', () => {
  assert.equal(loadRememberedDefaultsChoice(memoryStorage()), '');
  assert.equal(loadRememberedDefaultsChoice(memoryStorage({ [DEFAULTS_CHOICE_STORAGE]: 'new_only' })), 'new_only');
  assert.equal(loadRememberedDefaultsChoice(memoryStorage({ [DEFAULTS_CHOICE_STORAGE]: 'all' })), 'all');
});

test('loadRememberedDefaultsChoice ignores a value the modal never offered', () => {
  assert.equal(loadRememberedDefaultsChoice(memoryStorage({ [DEFAULTS_CHOICE_STORAGE]: 'everything' })), '');
  assert.equal(loadRememberedDefaultsChoice(memoryStorage({ [DEFAULTS_CHOICE_STORAGE]: '' })), '');
  assert.equal(loadRememberedDefaultsChoice(memoryStorage({ [DEFAULTS_CHOICE_STORAGE]: null })), '');
});

test('loadRememberedDefaultsChoice is safe when storage is missing or throws', () => {
  assert.equal(loadRememberedDefaultsChoice(undefined), '');
  assert.equal(loadRememberedDefaultsChoice(blockedStorage()), '');
});

test('saveRememberedDefaultsChoice stores a scope the modal offered', () => {
  const storage = memoryStorage();
  saveRememberedDefaultsChoice('all', storage);
  assert.equal(storage.data[DEFAULTS_CHOICE_STORAGE], 'all');
  assert.equal(loadRememberedDefaultsChoice(storage), 'all');

  saveRememberedDefaultsChoice('new_only', storage);
  assert.equal(loadRememberedDefaultsChoice(storage), 'new_only');
});

test('saveRememberedDefaultsChoice leaves an unknown scope out of storage', () => {
  const storage = memoryStorage({ [DEFAULTS_CHOICE_STORAGE]: 'all' });
  saveRememberedDefaultsChoice('everything', storage);
  assert.equal(storage.data[DEFAULTS_CHOICE_STORAGE], 'all');
  assert.equal(loadRememberedDefaultsChoice(storage), 'all');
});

test('saveRememberedDefaultsChoice clears the key on an empty choice', () => {
  const cleared = memoryStorage({ [DEFAULTS_CHOICE_STORAGE]: 'new_only' });
  saveRememberedDefaultsChoice('', cleared);
  assert.equal(loadRememberedDefaultsChoice(cleared), '');
  assert.equal(Object.prototype.hasOwnProperty.call(cleared.data, DEFAULTS_CHOICE_STORAGE), false);

  const nulled = memoryStorage({ [DEFAULTS_CHOICE_STORAGE]: 'all' });
  saveRememberedDefaultsChoice(null, nulled);
  assert.equal(loadRememberedDefaultsChoice(nulled), '');
});

test('saveRememberedDefaultsChoice is safe when storage throws', () => {
  assert.doesNotThrow(() => saveRememberedDefaultsChoice('all', blockedStorage()));
  assert.doesNotThrow(() => saveRememberedDefaultsChoice('', blockedStorage()));
  assert.doesNotThrow(() => saveRememberedDefaultsChoice('all', undefined));
});

test('defaultsChoiceLabel names a remembered scope and nothing else', () => {
  assert.equal(defaultsChoiceLabel('new_only'), 'New cards only');
  assert.equal(defaultsChoiceLabel('all'), 'All cards');
  assert.equal(defaultsChoiceLabel(''), '');
  assert.equal(defaultsChoiceLabel(undefined), '');
});