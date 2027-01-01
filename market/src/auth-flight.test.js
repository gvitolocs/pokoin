import assert from 'node:assert/strict';
import { test } from 'node:test';
import { BURST_MS, cardPose, flyInto, GATHER_MS, openingRadius, ringAngle, ringPlaces, SPIN_MS, WAIT_MAX_MS } from './auth-flight.js';

const WIDE = { width: 1440, height: 900 };
const starts = [[-590, -225], [590, -230], [-600, 225], [600, 234], [-367, 360], [374, 369], [-367, -387], [317, -391]].map(([x, y]) => ({ x, y }));

test('every card starts exactly where the page shows it', () => {
  const places = ringPlaces(starts);
  starts.forEach((start, i) => {
    const pose = cardPose({ start, place: places[i], t: 0, ...WIDE });
    assert.deepEqual([pose.x, pose.y, pose.z, pose.turn, pose.tilt].map((v) => Math.round(v * 1e6) / 1e6 + 0), [start.x, start.y, 0, 0, 0]);
  });
});

test('the ring speeds up, never turns back and stays under two turns a second', () => {
  let last = 0;
  let speed = 0;
  for (let t = 10; t <= WAIT_MAX_MS + BURST_MS; t += 10) {
    const angle = ringAngle(t);
    const now = (angle - last) / (Math.PI * 2) / 0.01;
    assert.ok(now > 0 && now < 2, `${now} turns a second at ${t}`);
    assert.ok(now >= speed - 0.02, `slower at ${t}`);
    last = angle;
    speed = now;
  }
});

test('the ring places are even and all different', () => {
  const places = ringPlaces(starts).sort((a, b) => a - b);
  places.forEach((place, k) => assert.ok(Math.abs(place - (k / 8) * Math.PI * 2) < 1e-9));
});

test('once gathered the cards fit the window, on a phone too', () => {
  for (const size of [WIDE, { width: 390, height: 844 }, { width: 320, height: 568 }]) {
    for (let t = GATHER_MS; t <= SPIN_MS; t += 50) {
      const { x, z } = cardPose({ start: { x: 0, y: 0 }, place: 1, t, ...size });
      assert.ok(Math.abs(x) * (1100 / (1100 - z)) < size.width / 2 + 60, `${size.width} at ${t}`);
    }
  }
});

test('at the end of the burst every card is out of the picture', () => {
  for (const place of ringPlaces(starts)) {
    const pose = cardPose({ start: starts[0], place, t: SPIN_MS + BURST_MS, o: 1, ...WIDE });
    const near = 1100 / Math.max(1, 1100 - pose.z);
    assert.ok(pose.fade === 0 || pose.z > 700 || Math.abs(pose.x) * near > 420 || Math.abs(pose.y) * near > 300, JSON.stringify(pose));
  }
});

test('the opening grows from nothing to the whole window', () => {
  assert.equal(openingRadius(0, 900), 0);
  assert.equal(openingRadius(1, 900), 900);
  assert.ok(openingRadius(0.6, 900) > openingRadius(0.5, 900));
});

test('without a window the page changes at once, and only once', async () => {
  let gone = 0;
  await flyInto({ cards: [], go: () => { gone += 1; } });
  assert.equal(gone, 1);
});
