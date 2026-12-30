import test from "node:test";
import assert from "node:assert/strict";
import {
  ACTIVE_IDLE_MS,
  activeFlag,
  isActive,
  lastActivityAt,
  markActivity,
  pageVisible,
  watchActivity,
} from "./chat-active.js";

test("a hidden page is never active, however fresh the input", () => {
  assert.equal(isActive(false, 1_000, 1_000), false);
  assert.equal(isActive(false, 0, 0), false);
});

test("a visible page is active only after input", () => {
  assert.equal(isActive(true, 0, 10_000), false, "a page nobody has touched is not a person");
  assert.equal(isActive(true, Number.NaN, 10_000), false);
  assert.equal(isActive(true, 10_000, 10_000), true);
});

test("the window is five minutes of no input", () => {
  assert.equal(ACTIVE_IDLE_MS, 5 * 60 * 1000);
  assert.equal(isActive(true, 1, ACTIVE_IDLE_MS + 1), true);
  assert.equal(isActive(true, 1, ACTIVE_IDLE_MS + 2), false);
});

test("the listeners remember input, and the flag needs a visible page with it", (t) => {
  const hadDocument = "document" in globalThis;
  const hadAddEventListener = typeof globalThis.addEventListener === "function";
  const document = globalThis.document;
  const addEventListener = globalThis.addEventListener;
  const attached = [];
  const fired = {};
  globalThis.addEventListener = (type, handler) => {
    attached.push(type);
    fired[type] = handler;
  };
  globalThis.document = { visibilityState: "hidden" };
  t.after(() => {
    if (hadDocument) globalThis.document = document;
    else delete globalThis.document;
    if (hadAddEventListener) globalThis.addEventListener = addEventListener;
    else delete globalThis.addEventListener;
  });

  watchActivity();
  watchActivity();
  assert.deepEqual(attached, ["pointerdown", "touchstart", "keydown"], "attached once, no timer");
  assert.equal(pageVisible(), false);

  const now = Date.now();
  markActivity(now - ACTIVE_IDLE_MS - 1);
  globalThis.document.visibilityState = "visible";
  assert.equal(pageVisible(), true);
  assert.equal(activeFlag(now), "", "input older than the window is spent");

  fired.pointerdown();
  assert.ok(lastActivityAt() >= now, "a mouse or touch press is noted");
  const pressed = lastActivityAt();
  assert.equal(activeFlag(pressed), "1");

  fired.keydown();
  fired.touchstart();
  // Measured from the input the listeners last recorded: two presses in the same
  // millisecond would otherwise move the window past a fixed `pressed`.
  const newest = lastActivityAt();
  assert.ok(newest >= pressed, "the keyboard and the touch screen restart it too");
  assert.equal(activeFlag(newest + ACTIVE_IDLE_MS), "1", "the window restarts at the last input");
  assert.equal(activeFlag(newest + ACTIVE_IDLE_MS + 1), "");

  globalThis.document.visibilityState = "hidden";
  assert.equal(activeFlag(pressed), "", "a background tab is not a person, however recent the input");
});
