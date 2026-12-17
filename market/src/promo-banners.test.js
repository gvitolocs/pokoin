import assert from 'node:assert/strict';
import test from 'node:test';

import {
  featuredPromoBanner,
  heroPromoBanners,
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
  assert.equal(rift.kicker, undefined);
  assert.deepEqual(promoLedeSegments(rift.lede), [
    { text: '353\u00a0cards', accent: true },
    { text: ' in the catalog.', accent: false },
  ]);
});

test('featuredPromoBanner preserves lede fallback without kicker label', () => {
  const slide = featuredPromoBanner({ newCardsSet: 'Delta Reign', lede: '', western: true });
  assert.equal(slide.kicker, undefined);
  assert.equal(slide.slug, 'delta-reign');
  assert.notEqual(slide.lede, slide.cta);
});

test('satellitePromoBanners prioritizes latest major expansion over largest/promos', () => {
  const slides = satellitePromoBanners([
    { expansionId: 4166, code: 'ogn', slug: 'origins', name: 'Origins', cardCount: 353 },
    { expansionId: 4299, code: 'sfd', slug: 'spiritforged', name: 'Spiritforged', cardCount: 302 },
    { expansionId: 4348, code: 'nnp', slug: 'nexus-night-promos', name: 'Nexus Night Promos', cardCount: 92 },
    { expansionId: 4425, code: 'unl', slug: 'unleashed', name: 'Unleashed', cardCount: 300 },
    { expansionId: 4521, code: 'ven', slug: 'vendetta', name: 'Vendetta', cardCount: 247 },
    { expansionId: 4522, code: 'rad', slug: 'radiance', name: 'Radiance', cardCount: 243 },
    { expansionId: 4947, code: 'prk', slug: 'project-k', name: 'Project K', cardCount: 83 },
    { expansionId: 4951, code: 'rfb', slug: 'rune-kit', name: 'Rune Kit', cardCount: 1 },
  ], 'Riftbound');
  assert.deepEqual(slides.map((s) => s.slug), ['radiance', 'vendetta', 'unleashed', 'spiritforged', 'origins']);
});

test('heroPromoBanners automatically promotes newly imported major Pokémon sets while keeping curated copy', () => {
  const slides = heroPromoBanners([
    { expansionId: 4999, code: 'nws', slug: 'nebula-storm', name: 'Nebula Storm', cardCount: 192, nationality: 'western' },
    { expansionId: 4943, code: 'smf', slug: 'smf', name: 'Ultra Sun Premium Trainer Box', cardCount: 20, nationality: 'japanese' },
    { expansionId: 4799, code: 'der', slug: 'delta-reign', name: 'Delta Reign', cardCount: 144, nationality: 'western' },
    { expansionId: 4679, code: '30c', slug: '30th-celebration', name: '30th Celebration', cardCount: 200, nationality: 'western' },
    { expansionId: 4519, code: 'wcd2025', slug: 'wcd2025', name: 'World Championship Decks 2025', cardCount: 99, nationality: 'western' },
  ], 'Pokémon', { pokemon: true, limit: 3 });
  assert.deepEqual(slides.map((s) => s.slug), ['nebula-storm', 'delta-reign', '30th-celebration']);
  assert.equal(slides[0].lede, '192\u00a0cards in the catalog.');
  assert.match(slides[1].lede, /Mega Rayquaza ex/);
});

test('heroPromoBanners falls back to curated Pokémon slides when an older API omits expansionId', () => {
  const slides = heroPromoBanners([
    { slug: '10th-movie-commemoration-set', name: '10th Movie Commemoration Set', cardCount: 11, nationality: 'japanese' },
    { slug: '11th-movie-commemoration-set', name: '11th Movie Commemoration Set', cardCount: 9, nationality: 'japanese' },
    { slug: '151', name: '151', cardCount: 208, nationality: 'western' },
    { slug: '25th-anniversary-collection', name: '25th Anniversary Collection', cardCount: 38, nationality: 'japanese' },
    { slug: '25th-anniversary-edition', name: '25th Anniversary Edition', cardCount: 25, nationality: 'japanese' },
  ], 'Pokémon', { pokemon: true, limit: 5 });
  assert.equal(slides.length, 5);
  assert.notEqual(slides[0].slug, '151');
});
