import test from "node:test";
import assert from "node:assert/strict";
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
