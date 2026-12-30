import test from "node:test";
import assert from "node:assert/strict";
import { isOnlineNow, presenceLine } from "./chat-presence.js";

const UTC = { timeZone: "UTC" };
const at = (year, month, day, hour, minute) => Date.UTC(year, month - 1, day, hour, minute);
// A reader standing at half past eleven on the night of 30 December 2026.
const NOW = at(2026, 12, 30, 23, 30);

test("the server's online answer is the whole line", () => {
  assert.equal(presenceLine({ online: true, lastSeenAt: at(2026, 12, 30, 23, 20) }, { now: NOW, ...UTC }), "online");
});

test("seen earlier today is said with its clock time, on a 24-hour clock", () => {
  assert.equal(
    presenceLine({ online: false, lastSeenAt: at(2026, 12, 30, 14, 5) }, { now: NOW, ...UTC }),
    "last seen today at 14:05",
  );
  assert.equal(
    presenceLine({ online: false, lastSeenAt: at(2026, 12, 30, 0, 0) }, { now: NOW, ...UTC }),
    "last seen today at 00:00",
  );
});

test("seen on the previous day is said as yesterday", () => {
  assert.equal(
    presenceLine({ online: false, lastSeenAt: at(2026, 12, 29, 21, 40) }, { now: NOW, ...UTC }),
    "last seen yesterday at 21:40",
  );
});

test("a longer while back is a date, and the year only when it is not this year", () => {
  assert.equal(
    presenceLine({ online: false, lastSeenAt: at(2026, 12, 12, 9, 0) }, { now: NOW, ...UTC }),
    "last seen 12 December",
  );
  assert.equal(
    presenceLine({ online: false, lastSeenAt: at(2026, 1, 7, 9, 0) }, { now: NOW, ...UTC }),
    "last seen 7 January",
  );
  assert.equal(
    presenceLine({ online: false, lastSeenAt: at(2025, 12, 12, 9, 0) }, { now: NOW, ...UTC }),
    "last seen 12 December 2025",
  );
});

test("the day is the reader's, so a zone can move an instant to today", () => {
  const seen = at(2026, 12, 29, 23, 30);
  const now = at(2026, 12, 30, 1, 0);
  assert.equal(
    presenceLine({ online: false, lastSeenAt: seen }, { now, timeZone: "UTC" }),
    "last seen yesterday at 23:30",
  );
  // The same two instants, a zone five hours behind: both are still 29 December.
  assert.equal(
    presenceLine({ online: false, lastSeenAt: seen }, { now, timeZone: "America/New_York" }),
    "last seen today at 18:30",
  );
});

test("nothing is said when the answer is not known", () => {
  assert.equal(presenceLine(null, { now: NOW, ...UTC }), "");
  assert.equal(presenceLine(undefined, { now: NOW, ...UTC }), "");
  assert.equal(presenceLine({}, { now: NOW, ...UTC }), "");
  assert.equal(presenceLine({ online: true }, { now: NOW, ...UTC }), "");
  assert.equal(presenceLine({ online: false, lastSeenAt: 0 }, { now: NOW, ...UTC }), "");
  assert.equal(presenceLine({ online: false, lastSeenAt: "not a time" }, { now: NOW, ...UTC }), "");
  assert.equal(presenceLine({ online: false, lastSeenAt: "2026-12-29T21:40:00.000Z" }, { now: NOW, ...UTC }),
    "last seen yesterday at 21:40");
});

test("the dot follows only the server's online flag", () => {
  assert.equal(isOnlineNow({ online: true, lastSeenAt: NOW }), true);
  assert.equal(isOnlineNow({ online: false, lastSeenAt: NOW }), false);
  assert.equal(isOnlineNow({ lastSeenAt: NOW }), false);
  assert.equal(isOnlineNow(null), false);
});
