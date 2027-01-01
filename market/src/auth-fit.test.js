import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { fitScale, keepFitting, SMALLEST } from './auth-fit.js';

test('a tall window shows the panel at full size, a lower one just small enough', () => {
  assert.equal(fitScale(900, 518), 1);
  for (const height of [743, 700, 640, 560]) {
    const scale = fitScale(height, 594);
    assert.ok(scale * (112 + 594 + 88) <= height, `${height}: ${scale}`);
    assert.ok(scale > 0.69);
  }
});

test('it never becomes too small to use, and nonsense is full size', () => {
  assert.equal(fitScale(300, 594), SMALLEST);
  assert.equal(fitScale(0, 594), 1);
  assert.equal(fitScale(800, 0), 1);
});

test('it follows the window and what the panel shows, and lets go', () => {
  const heard = new Map();
  let observed = null;
  const win = {
    innerHeight: 743,
    ResizeObserver: class { constructor(fn) { this.fn = fn; } observe() { observed = this.fn; } disconnect() { observed = null; } },
    addEventListener: (name, fn) => heard.set(name, fn),
    removeEventListener: (name) => heard.delete(name),
  };
  const set = {};
  const names = new Set();
  const root = {
    style: { setProperty: (name, value) => { set[name] = value; } },
    classList: { toggle: (name, on) => (on ? names.add(name) : names.delete(name)) },
  };
  const panel = { offsetHeight: 518 };
  const stop = keepFitting(root, panel, win);
  assert.equal(set['--as-fit'], 1);
  panel.offsetHeight = 594;
  observed();
  assert.ok(set['--as-fit'] < 1);
  win.innerHeight = 400;
  heard.get('resize')();
  assert.ok(names.has('is-low'));
  stop();
  assert.equal(heard.size, 0);
  assert.equal(observed, null);
});

test('nothing drawn over a button catches its press, and no button moves away from the pointer', () => {
  const css = readFileSync(new URL('./auth-stage.css', import.meta.url), 'utf8');
  const rule = (selector) => css.split(`\n${selector} {`)[1]?.split('}')[0] || '';
  assert.match(rule('.as-tile::after'), /pointer-events: none/);
  for (const button of ['.as-tile', '.as-go']) {
    assert.doesNotMatch(rule(`${button}:hover`), /translate|scale\(0/, button);
    assert.match(rule(`${button}:active`), /transform: none/, button);
  }
});
