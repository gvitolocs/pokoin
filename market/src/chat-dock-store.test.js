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
