import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import {
  closeChatDock,
  getChatDock,
  openChatList,
  openThread,
  pinChatDock,
} from "./chat-dock-store.js";

test("hover-opening the chat dock sets hoverOpened and pinChatDock pins it", () => {
  closeChatDock();
  assert.equal(getChatDock().open, false);
  assert.equal(getChatDock().hoverOpened, false);

  openChatList(undefined, { hover: true });
  assert.equal(getChatDock().open, true);
  assert.equal(getChatDock().view, "list");
  assert.equal(getChatDock().hoverOpened, true);

  pinChatDock();
  assert.equal(getChatDock().open, true);
  assert.equal(getChatDock().hoverOpened, false);

  closeChatDock();
  assert.equal(getChatDock().open, false);
  assert.equal(getChatDock().hoverOpened, false);
});

test("explicit openChatList or openThread pins a hover-opened dock", () => {
  closeChatDock();
  openChatList(undefined, { hover: true });
  assert.equal(getChatDock().hoverOpened, true);

  openChatList();
  assert.equal(getChatDock().hoverOpened, false);

  closeChatDock();
  openChatList(undefined, { hover: true });
  assert.equal(getChatDock().hoverOpened, true);

  openThread("poko", "Poko");
  assert.equal(getChatDock().open, true);
  assert.equal(getChatDock().view, "thread");
  assert.equal(getChatDock().hoverOpened, false);

  closeChatDock();
});

test("card drag ghosts and hover zoom stack above the floating chat dock", () => {
  const zIndexOf = (file, selector) => {
    const css = readFileSync(new URL(file, import.meta.url), "utf8");
    const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const match = css.match(new RegExp(`${escaped}\\s*\\{[^}]*?z-index:\\s*(\\d+)`));
    assert.ok(match, `expected z-index for ${selector} in ${file}`);
    return Number(match[1]);
  };
  const chatTop = Math.max(
    zIndexOf("./chat-dock.css", ".chat-dock-shell"),
    zIndexOf("./chat-dock.css", ".chat-dock"),
    zIndexOf("./chat-dock.css", ".chat-fab"),
  );
  assert.ok(zIndexOf("./styles.css", ".drag-stack") > chatTop);
  assert.ok(zIndexOf("./desk.css", ".pokoin-drag-ghost") > chatTop);
  assert.ok(zIndexOf("./search-box.css", ".suggest-hover") > chatTop);
});

test("the list thumbnail is a box that css can size", () => {
  // Comments go first: a note of why a rule stands is not one of its declarations.
  const css = readFileSync(new URL("./chat-dock.css", import.meta.url), "utf8")
    .replace(/\/\*[\s\S]*?\*\//g, "");
  const body = (selector) => {
    // A rule stands for the selector itself, not for a longer one that ends with it: the row of
    // `.poko-list.is-loading .poko-list-row` fades rows, it does not lay them out.
    for (const rule of css.matchAll(/([^{};@]+)\{([^{}]*)\}/g)) {
      if (rule[1].split(",").map((one) => one.trim()).includes(selector)) return rule[2];
    }
    assert.fail(`expected a rule for ${selector} in chat-dock.css`);
    return "";
  };
  const declared = (rule, property) => new RegExp(`(?:^|;)\\s*${property}:\\s*([^;]+)`).exec(rule)?.[1].trim();

  const thumb = body(".poko-list-thumb");
  // An inline box takes no width, no height and no clipping, and the thumb is a span: without a
  // block-level display the design's card shape is a 1px line and a row has no picture at all.
  const display = declared(thumb, "display");
  assert.ok(["block", "flex", "grid"].includes(display), `display of .poko-list-thumb is ${display}`);
  const width = Number((declared(thumb, "width") || "").match(/^([\d.]+)px$/)?.[1]);
  const height = Number((declared(thumb, "height") || "").match(/^([\d.]+)px$/)?.[1]);
  assert.ok(width > 0 && height > 0, "the thumb names its width and its height in px");
  assert.ok(height > width, `a card stands taller than it is wide, not ${width} × ${height}`);
  assert.match(declared(thumb, "overflow") || "", /^hidden$|^clip$/, "a scan is cut to the box");

  // The row gives the box a column of its own width, and the link around it is the box and
  // nothing more: a wider column, or a link that carries a line of its own, stretches the row.
  const columns = declared(body(".poko-list-row"), "grid-template-columns").split(/\s+/);
  assert.equal(columns[1], `${width}px`, "column 2 of the row is the thumb width");
  assert.equal(declared(body(".poko-list-thumb-link"), "display"), "block");
  assert.match(declared(body(".poko-list-thumb-link"), "line-height") || "", /^0(px)?$/, "no leading beside the box");
});
