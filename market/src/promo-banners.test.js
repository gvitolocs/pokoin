import assert from 'node:assert/strict';
import test from 'node:test';

import { GAMES } from './game.js';
import {
  featuredPromoBanner,
  HERO_EXPANSION_QUOTES,
  heroPromoBanners,
  PROMO_BANNERS,
  promoLedeSegments,
  readStoredPromoBanners,
  rememberPromoBanners,
  resolveHeroQuote,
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

test('promoLedeSegments uses explicit slide highlights when provided and falls back cleanly for unknown games', () => {
  const mega = PROMO_BANNERS.find((b) => b.slug === 'phantasmal-flames');
  const segs = promoLedeSegments(mega.lede, mega.highlights);
  assert.deepEqual(segs.filter((s) => s.accent).map((s) => s.text), ['Mega Charizard X ex', '90\u00a0damage']);

  const [rift] = satellitePromoBanners([{ slug: 'origins', name: 'Origins', cardCount: 353 }], 'Riftbound');
  assert.equal(rift.kicker, undefined);
  assert.match(rift.lede, /Runeterra/);
  assert.ok(promoLedeSegments(rift.lede, rift.highlights).some((s) => s.accent));

  const [unknown] = satellitePromoBanners([{ slug: 'mystery-set', name: 'Mystery Set', cardCount: 353 }], 'Unknown TCG');
  assert.deepEqual(promoLedeSegments(unknown.lede), [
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
  for (const slide of slides) {
    assert.doesNotMatch(slide.lede, /in the catalog/i);
    assert.ok(Array.isArray(slide.highlights) && slide.highlights.length > 0);
  }
});

test('heroPromoBanners automatically promotes newly imported major Pokémon sets with authentic quotes', () => {
  const slides = heroPromoBanners([
    { expansionId: 4999, code: 'nws', slug: 'nebula-storm', name: 'Nebula Storm', cardCount: 192, nationality: 'western' },
    { expansionId: 4943, code: 'smf', slug: 'smf', name: 'Ultra Sun Premium Trainer Box', cardCount: 20, nationality: 'japanese' },
    { expansionId: 4799, code: 'der', slug: 'delta-reign', name: 'Delta Reign', cardCount: 144, nationality: 'western' },
    { expansionId: 4679, code: '30c', slug: '30th-celebration', name: '30th Celebration', cardCount: 200, nationality: 'western' },
    { expansionId: 4610, code: 'chr', slug: 'chaos-rising', name: 'Chaos Rising', cardCount: 122, nationality: 'western' },
    { expansionId: 4519, code: 'wcd2025', slug: 'wcd2025', name: 'World Championship Decks 2025', cardCount: 99, nationality: 'western' },
  ], 'Pokémon', { gameId: 'pokemon', pokemon: true, limit: 4 });
  assert.deepEqual(slides.map((s) => s.slug), ['nebula-storm', 'delta-reign', '30th-celebration', 'chaos-rising']);
  assert.doesNotMatch(slides[0].lede, /in the catalog/i);
  assert.match(slides[1].lede, /Mega Rayquaza ex/);
  assert.match(slides[2].lede, /30 years/);
  assert.match(slides[3].lede, /Mega Evolution/);
});

test('heroPromoBanners falls back to curated Pokémon slides when an older API omits expansionId', () => {
  const slides = heroPromoBanners([
    { slug: '10th-movie-commemoration-set', name: '10th Movie Commemoration Set', cardCount: 11, nationality: 'japanese' },
    { slug: '11th-movie-commemoration-set', name: '11th Movie Commemoration Set', cardCount: 9, nationality: 'japanese' },
    { slug: '151', name: '151', cardCount: 208, nationality: 'western' },
    { slug: '25th-anniversary-collection', name: '25th Anniversary Collection', cardCount: 38, nationality: 'japanese' },
    { slug: '25th-anniversary-edition', name: '25th Anniversary Edition', cardCount: 25, nationality: 'japanese' },
  ], 'Pokémon', { gameId: 'pokemon', pokemon: true, limit: 5 });
  assert.equal(slides.length, 5);
  assert.notEqual(slides[0].slug, '151');
});

test('resolveHeroQuote scopes shared expansion slugs by gameId without cross-TCG collisions', () => {
  const tfWave1 = resolveHeroQuote({ gameId: 'transformers', slug: 'wave-1' });
  const aosWave1 = resolveHeroQuote({ gameId: 'age_of_sigmar_champions', slug: 'wave-1' });
  assert.match(tfWave1.lede, /Autobots and Decepticons/);
  assert.match(aosWave1.lede, /Mortal Realms/);
  assert.notEqual(tfWave1.lede, aosWave1.lede);

  const crPromo = resolveHeroQuote({ gameId: 'cookierun', slug: 'promotion-cards' });
  const narutoPromo = resolveHeroQuote({ gameId: 'naruto', slug: 'promotion-cards' });
  assert.match(crPromo.lede, /Braverse/);
  assert.match(narutoPromo.lede, /Hidden Leaf/);
  assert.notEqual(crPromo.lede, narutoPromo.lede);
});

test('HERO_EXPANSION_QUOTES covers every registered TCG with valid highlights and no catalog boilerplate', () => {
  const gameIds = Object.keys(GAMES);
  for (const id of gameIds) {
    const def = HERO_EXPANSION_QUOTES._gameDefaults?.[id];
    assert.ok(def?.lede, `missing _gameDefaults.${id}`);
    assert.doesNotMatch(def.lede, /in the catalog/i);
    assert.ok(Array.isArray(def.highlights) && def.highlights.length > 0, `missing highlights for _gameDefaults.${id}`);
    for (const hi of def.highlights) {
      assert.ok(def.lede.includes(hi), `highlight "${hi}" missing from _gameDefaults.${id} lede`);
    }

    const sets = HERO_EXPANSION_QUOTES.games?.[id];
    assert.ok(sets && Object.keys(sets).length > 0, `missing expansion quotes for ${id}`);
    for (const [slug, entry] of Object.entries(sets)) {
      assert.ok(entry?.lede && entry.lede.length <= 130, `invalid lede length for ${id}.${slug}: ${entry?.lede?.length}`);
      assert.doesNotMatch(entry.lede, /in the catalog/i, `boring fallback in ${id}.${slug}`);
      assert.ok(Array.isArray(entry.highlights) && entry.highlights.length > 0, `missing highlights for ${id}.${slug}`);
      for (const hi of entry.highlights) {
        assert.ok(entry.lede.includes(hi), `highlight "${hi}" missing from ${id}.${slug} lede`);
      }
    }
  }
});

test('readStoredPromoBanners ignores stale v3 cache entries and reads v4 slides', () => {
  const mem = new Map();
  const store = {
    getItem: (k) => (mem.has(k) ? mem.get(k) : null),
    setItem: (k, v) => mem.set(k, String(v)),
  };
  store.setItem('pokoin.promoBanners.v3.pokemon', JSON.stringify([
    { slug: 'chaos-rising', title: 'Chaos Rising', lede: '122 cards in the catalog.' },
  ]));
  assert.deepEqual(readStoredPromoBanners('pokemon', store), []);

  rememberPromoBanners('pokemon', [
    { slug: 'chaos-rising', title: 'Chaos Rising', lede: 'Chaos sweeps the city.' },
  ], store);
  const loaded = readStoredPromoBanners('pokemon', store);
  assert.equal(loaded.length, 1);
  assert.equal(loaded[0].lede, 'Chaos sweeps the city.');
});
