import test from 'node:test';
import assert from 'node:assert/strict';
import { focusSelectedOption, handleListboxKeyDown } from './a11y.js';

function makeOption(label, selected = false) {
  let focused = false;
  return {
    label,
    selected,
    focus() {
      focused = true;
      globalThis.document.activeElement = this;
    },
    get focused() { return focused; },
  };
}

function makeList(options) {
  return {
    querySelector(sel) {
      if (sel.includes('aria-selected="true"')) return options.find((o) => o.selected) || null;
      return options[0] || null;
    },
    querySelectorAll() {
      return options;
    },
  };
}

test('focusSelectedOption focuses aria-selected option or falls back to first', () => {
  globalThis.document = { activeElement: null };
  const a = makeOption('NM', false);
  const b = makeOption('SP', true);
  const picked = focusSelectedOption(makeList([a, b]));
  assert.equal(picked, b);
  assert.equal(globalThis.document.activeElement, b);

  const c = makeOption('EN', false);
  const d = makeOption('IT', false);
  const first = focusSelectedOption(makeList([c, d]));
  assert.equal(first, c);
  assert.equal(globalThis.document.activeElement, c);
});

test('handleListboxKeyDown navigates ArrowDown/ArrowUp/Home/End and restores trigger focus on Escape', () => {
  const trigger = makeOption('Trigger');
  const a = makeOption('A');
  const b = makeOption('B');
  const c = makeOption('C');
  const list = makeList([a, b, c]);
  globalThis.document = { activeElement: a };

  let closed = false;
  const ev = (key) => ({
    key,
    defaultPrevented: false,
    stopped: false,
    preventDefault() { this.defaultPrevented = true; },
    stopPropagation() { this.stopped = true; },
  });

  const down = ev('ArrowDown');
  assert.equal(handleListboxKeyDown(down, list, { onClose: () => { closed = true; }, triggerEl: trigger }), true);
  assert.equal(globalThis.document.activeElement, b);
  assert.equal(down.defaultPrevented, true);

  const end = ev('End');
  handleListboxKeyDown(end, list, { onClose: () => { closed = true; }, triggerEl: trigger });
  assert.equal(globalThis.document.activeElement, c);

  const wrap = ev('ArrowDown');
  handleListboxKeyDown(wrap, list, { onClose: () => { closed = true; }, triggerEl: trigger });
  assert.equal(globalThis.document.activeElement, a);

  const esc = ev('Escape');
  handleListboxKeyDown(esc, list, { onClose: () => { closed = true; }, triggerEl: trigger });
  assert.equal(closed, true);
  assert.equal(esc.stopped, true);
  assert.equal(globalThis.document.activeElement, trigger);
});
