import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import {
  afterHero,
  heroOpen,
  holdForHero,
  holdIfDeskPath,
  isDeskPath,
  onHeroGate,
  releaseHero,
} from './hero-gate.js';

describe('hero-gate', () => {
  it('matches card desk paths and rejects set, versions, and home paths', () => {
    assert.equal(isDeskPath('/marketplace/en/cards/848280/lucario'), true);
    assert.equal(isDeskPath('/one-piece/marketplace/en/cards/12345/luffy'), true);
    assert.equal(isDeskPath('/marketplace/zht/cards/826050'), true);
    assert.equal(isDeskPath('/marketplace/sets/30th-celebration-simplified-chinese'), false);
    assert.equal(isDeskPath('/marketplace/en/cards/848280/lucario/versions'), false);
    assert.equal(isDeskPath('/marketplace'), false);
    assert.equal(isDeskPath(''), false);
  });

  it('holds only on desk paths and opens immediately on releaseHero', () => {
    releaseHero();
    assert.equal(heroOpen(), true);
    assert.equal(holdIfDeskPath('/marketplace/sets/30th-celebration-simplified-chinese'), false);
    assert.equal(heroOpen(), true);

    const events = [];
    const stop = onHeroGate((open) => events.push(open));
    let ran = 0;
    assert.equal(holdIfDeskPath('/marketplace/en/cards/848280/lucario', 5000), true);
    assert.equal(heroOpen(), false);
    afterHero(() => { ran += 1; });
    assert.equal(ran, 0);

    releaseHero();
    assert.equal(heroOpen(), true);
    assert.equal(ran, 1);
    assert.deepEqual(events, [false, true]);
    stop();
  });

  it('is idempotent when releaseHero is called repeatedly after holdForHero', () => {
    holdForHero(5000);
    assert.equal(heroOpen(), false);
    releaseHero();
    releaseHero();
    assert.equal(heroOpen(), true);
  });
});
