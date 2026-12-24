import test from 'node:test';
import assert from 'node:assert/strict';
import { isInteractiveTarget, shortcutFor } from './scan-shortcuts.js';

/** The map only reads these fields, so a plain object stands in for a focused node. */
function el({ tag = 'DIV', type = '', role = '', attrs = {} } = {}) {
  return {
    tagName: tag,
    type,
    dataset: null,
    getAttribute: (name) => (name === 'role' ? role : (Object.hasOwn(attrs, name) ? attrs[name] : null)),
  };
}

const press = (key, target, extra = {}) => ({ key, target, ...extra });
const QUEUE = el({ tag: 'DIV', role: 'grid' });
const ROW = el({ tag: 'DIV', role: 'row' });

test('isInteractiveTarget names the controls Enter and Space activate', () => {
  for (const tag of ['BUTTON', 'A', 'SUMMARY', 'SELECT']) {
    assert.equal(isInteractiveTarget(el({ tag })), true, `${tag} is a control`);
  }
  for (const type of ['checkbox', 'radio', 'button', 'submit', 'reset']) {
    assert.equal(isInteractiveTarget(el({ tag: 'INPUT', type })), true, `input[type=${type}] is a control`);
  }
  for (const role of ['button', 'menuitem', 'option', 'checkbox', 'switch', 'tab']) {
    assert.equal(isInteractiveTarget(el({ tag: 'SPAN', role })), true, `[role=${role}] is a control`);
  }
});

test('isInteractiveTarget leaves typing, containers and nothing alone', () => {
  for (const type of ['text', 'number', 'search', 'range', 'color', '']) {
    assert.equal(isInteractiveTarget(el({ tag: 'INPUT', type })), false, `input[type=${type}] is typed into`);
  }
  assert.equal(isInteractiveTarget(el({ tag: 'TEXTAREA' })), false);
  assert.equal(isInteractiveTarget(el({ tag: 'DIV', role: 'grid' })), false);
  assert.equal(isInteractiveTarget(el({ tag: 'DIV', role: 'row' })), false);
  assert.equal(isInteractiveTarget(el({ tag: 'DIV' })), false);
  assert.equal(isInteractiveTarget(null), false);
  assert.equal(isInteractiveTarget('button'), false);
});

test('Enter and Space reach a focused button or checkbox natively (P0-WEB-2)', () => {
  const button = el({ tag: 'BUTTON' });
  const checkbox = el({ tag: 'INPUT', type: 'checkbox' });
  for (const key of ['Enter', ' ']) {
    assert.equal(shortcutFor(press(key, button), {}), null, `${key} on a button is the browser's click`);
    assert.equal(shortcutFor(press(key, checkbox), {}), null, `${key} on a checkbox is its toggle`);
  }
  // A button has no use for a typed character, so it goes to the desk: a click on
  // the queue used to switch the row keys off until a field was typed in again.
  assert.deepEqual(shortcutFor(press('q', button), {}), shortcutFor(press('q', QUEUE), {}));
  assert.deepEqual(shortcutFor(press('.', el({ tag: 'SPAN', role: 'switch' })), {}), shortcutFor(press('.', QUEUE), {}));
});

test('a clicked control gives the plain keys back to the desk (P0-WEB-2 follow-up)', () => {
  const controls = [
    el({ tag: 'BUTTON' }),
    el({ tag: 'A' }),
    el({ tag: 'INPUT', type: 'checkbox' }),
    el({ tag: 'DIV', role: 'tab' }),
  ];
  for (const control of controls) {
    for (const key of ['q', '7', '/', '?']) {
      assert.deepEqual(shortcutFor(press(key, control), {}), shortcutFor(press(key, QUEUE), {}), `${key} runs the desk`);
    }
    assert.equal(shortcutFor(press(' ', control), {}), null, 'Space stays the control toggle');
  }
  assert.equal(shortcutFor(press('Escape', el({ tag: 'BUTTON' })), {}), null, 'Escape on a control is unchanged');
});

test('a typed character stays with a list entry or a menu item', () => {
  for (const role of ['option', 'menuitem']) {
    const control = el({ tag: 'DIV', role });
    assert.equal(shortcutFor(press('q', control), {}), null, `[role=${role}] jumps to the entry the letter starts`);
    assert.equal(shortcutFor(press(' ', control), {}), null, `Space on [role=${role}] is its own selection`);
  }
});

test('the queue and its rows keep Enter and Space as confirm (P0-WEB-2)', () => {
  assert.deepEqual(shortcutFor(press('Enter', QUEUE), {}), { command: 'confirm' });
  assert.deepEqual(shortcutFor(press(' ', ROW), {}), { command: 'confirm' });
  assert.deepEqual(shortcutFor(press('Enter', el({ tag: 'BODY' })), {}), { command: 'confirm' });
  assert.equal(shortcutFor(press('Enter', QUEUE, { repeat: true }), {}), null, 'no auto-repeat adds');
});

test('keys with no native meaning on a control still drive the desk', () => {
  const button = el({ tag: 'BUTTON' });
  assert.deepEqual(shortcutFor(press('ArrowDown', button), {}), { command: 'move', delta: 1 });
  assert.deepEqual(shortcutFor(press('Delete', button), {}), { command: 'remove' });
  assert.deepEqual(shortcutFor(press('ArrowDown', button, { altKey: true }), {}), { command: 'nextAttention' });
});

test('Escape on a control is the control business, never the destructive cancel (P0-WEB-3)', () => {
  assert.equal(shortcutFor(press('Escape', el({ tag: 'BUTTON' })), {}), null);
  assert.equal(shortcutFor(press('Escape', el({ tag: 'SELECT' })), {}), null);
  assert.equal(shortcutFor(press('Escape', el({ tag: 'INPUT', type: 'checkbox' })), {}), null);
  assert.equal(shortcutFor(press('Escape', el({ tag: 'DIV', role: 'option' })), {}), null);
  // Off the controls, Escape is still the desk's own cancel.
  assert.deepEqual(shortcutFor(press('Escape', QUEUE), {}), { command: 'cancel' });
  assert.deepEqual(shortcutFor(press('Escape', ROW), {}), { command: 'cancel' });
  // A text editor is not a control: it has to stop the event itself, which is what the
  // inline editors in solid/src/pages/scan-desk now do.
  assert.deepEqual(shortcutFor(press('Escape', el({ tag: 'INPUT', type: 'text' })), {}), { command: 'cancel' });
});

test('typing in a field stays typing', () => {
  const text = el({ tag: 'INPUT', type: 'text' });
  assert.equal(shortcutFor(press('q', text), {}), null);
  assert.equal(shortcutFor(press('Enter', text), {}), null);
  assert.equal(shortcutFor(press(' ', text), {}), null);
});

test('the PowerTools Quantity field is the one input that answers hotkeys', () => {
  const qty = el({ tag: 'INPUT', type: 'text', attrs: { 'data-pokoin-hotkeys': 'qty' } });
  const ctx = { draftActive: true };
  assert.deepEqual(shortcutFor(press('Enter', qty), ctx), { command: 'confirm' });
  assert.deepEqual(shortcutFor(press(' ', qty), ctx), { command: 'confirm' });
  assert.deepEqual(shortcutFor(press('c', qty), ctx), { command: 'duplicate' });
  assert.equal(shortcutFor(press('7', qty), ctx), null, 'digits type the quantity');
});

test('a modal keeps every key except its own Escape', () => {
  const ctx = { modalOpen: true };
  assert.equal(shortcutFor(press('Enter', QUEUE), ctx), null);
  assert.equal(shortcutFor(press('q', QUEUE), ctx), null);
  assert.deepEqual(shortcutFor(press('Escape', QUEUE), ctx), { command: 'cancel' });
});
