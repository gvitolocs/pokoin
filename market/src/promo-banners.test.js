import assert from 'node:assert/strict';
import test from 'node:test';

import {
  featuredPromoBanner,
  PROMO_BANNERS,
  promoLedeSegments,
  satellitePromoBanners,
} from './promo-banners.js';

test('promoLedeSegments highlights featured card names and expansion callouts automatically', () => {
  const segs = promoLedeSegments('Mega Rayquaza ex is back for the first time since Ancient Origins.');
  assert.deepEqual(segs, [
    { text: 'Mega Rayquaza ex', accent: true },
    { text: ' is back for the first time since ', accent: false },
    { text: 'Ancient Origins', accent: true },
    { text: '.', accent: false },
  ]);
});

test('promoLedeSegments uses explicit slide highlights when provided and supports satellite counts', () => {
  const mega = PROMO_BANNERS.find((b) => b.slug === 'phantasmal-flames');
  const segs = promoLedeSegments(mega.lede, mega.highlights);
  assert.deepEqual(segs.filter((s) => s.accent).map((s) => s.text), ['Mega Charizard X ex', '90\u00a0damage']);

  const [rift] = satellitePromoBanners([{ slug: 'origins', name: 'Origins', cardCount: 353 }], 'Riftbound');
  assert.equal(rift.kicker, 'Riftbound · Expansion');
  assert.deepEqual(promoLedeSegments(rift.lede), [
    { text: '353\u00a0cards', accent: true },
    { text: ' in the catalog.', accent: false },
  ]);
});

test('featuredPromoBanner sets a clean kicker and preserves lede fallback', () => {
  const slide = featuredPromoBanner({ newCardsSet: 'Delta Reign', lede: '', western: true });
  assert.equal(slide.kicker, 'Newest Expansion');
  assert.equal(slide.slug, 'delta-reign');
  assert.notEqual(slide.lede, slide.cta);
});
