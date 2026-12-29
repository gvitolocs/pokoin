/**
 * PIPELINE BLOCK: one free-text scoring model (SPA, pure/shared-capable)
 * --------------------------------------------------------------------
 * The single query-understanding path for ordinary free-text Singles search.
 * Replaces the old fork between resolveSuggestQuery/resolverOwns and
 * parseTypedQuery's destructive set-peeling — two engines whose different
 * typo/fuzzy semantics silently changed the candidate universe.
 *
 * Contract:
 *   tokenize once (non-destructive)
 *     → derive per-token evidence against the active-language doc fields
 *     → score EVERY candidate with ONE model (coverage-first, quality tiebreak)
 *     → rank.
 * Recognition (name / set / artist) only ADDS evidence. It never deletes a
 * token, never turns a fuzzy guess into a hard constraint, and never selects a
 * different candidate pipeline. Hard universe constraints (print bucket, scope,
 * collector-number) stay OUTSIDE this module, applied after ranking.
 *
 * MULTILINGUAL (server-authoritative): the local vocab is English-only, so the
 * derived index carries English evidence. Localized names/sets are authored
 * server-side and arrive on hydrated rows as localized_name / localized_set
 * scoped to the selected search language. docFromPrinting exposes both as
 * language-tagged fields; the SAME token model scores them. Active languages
 * are [selected, en] (just [en] when English is selected) — never every
 * language at once. A selected-language match earns a SMALL bias over English,
 * never a ranking wall, and English stays fully searchable in every language.
 *
 * Revert: suggest-live.js free-text branch back to rank(nameQuery) + tokenPeeled.
 */

import {
  ART_ALIAS_COMPACT,
  NAME_POOL,
  RARITY_ALIAS_COMPACT,
  RARITY_PHRASE_COMPACT,
  compactQuery,
  eraHalfAt,
  eraPhraseAt,
  eraWordAlias,
  exactSetAlias,
  isModifierWord,
  maxDistance,
  parseCollectorWord,
  prefixEditDistance,
  printingMatchesArtFilter,
  printingMatchesNumberFilter,
  printingMatchesRarityFilter,
  printingMatchesSetFilter,
  rankNames,
} from './suggest-rank.js';
import { ARTIST_POOL, SET_POOL, expansionNationality } from './suggest-catalog.js';
import { printBucket } from './print-bucket.js';

// --- Relative scoring weights (documented; no per-card magic) -----------------
// Ordering only; exact values are simple and deliberately coarse.
//
//   coverage  (how many query tokens the candidate satisfies)   DOMINATES
//   quality   (how strong each token's best evidence is)        TIEBREAK 1
//   prior     (catalog popularity)                              TIEBREAK 2
//
// A candidate covering token1+token2 always outranks one covering only token1,
// regardless of popularity. When two candidates cover the same tokens, the one
// whose evidence is stronger (exact name > typo name > set) wins.
export const COVERAGE_UNIT = 1000;
export const QUALITY_UNIT = 10;

// Per-token evidence quality, 0..1. Field-quality model (small + explainable):
//   name        strongest (a card literally titled with your word)
//   collector   extremely specific — an exact printed number is very
//               discriminative, so it sits just under an exact name
//   artist/set  strong contextual evidence
//   rarity/art  supporting evidence
// Exact name evidence beats metadata; accepted name typos retain confidence
// proportional to the fraction of letters preserved. Coverage dominates.
export const Q_NAME_EXACT = 1.0;
export const Q_NAME_PREFIX = 0.7; // query token is a prefix of a name token (pika → Pikachu)
// One/two letters are ambiguous. Joint name+set evidence should beat either
// reading alone, while a long cohort of name completions cannot bury the set.
export const Q_NAME_SHORT_PREFIX = 0.25;
export const Q_NAME_TYPO = 0.65; // scaled by 1 - edit distance / query length
export const Q_COLLECTOR = 0.9; // exact printed collector number (n, n/m, SH1, 74a)
export const Q_ARTIST_EXACT = 0.6;
export const Q_ARTIST_PREFIX = 0.42;
// A one-edit illustrator (`komiye` → Komiya) must cover that token. Zero
// made the resolver bind the artist while the popup still ranked popular
// printings of the name alone.
export const Q_ARTIST_TYPO = 0.35;
export const Q_SET_EXACT = 0.5; // literal set-name word, or a set/era alias (hgss, sl)
export const Q_SET_ERA = 0.42; // an official expansion of the typed era
export const Q_SET_ERA_PRODUCT = 0.36; // that era's decks, kits and stamped reprints
export const Q_SET_PREFIX = 0.32;
export const Q_SET_TYPO = 0.18;
export const Q_NUMBER = 0.4; // lexical number-field match (weaker than a parsed collector)
export const Q_RARITY = 0.35; // rarity word or alias (sr → secret)
export const Q_ART = 0.35; // illustration / art alias (ir, sir, fa, illustrazione)

// Tight-match preference: when two candidates cover the same tokens equally,
// the one whose name has FEWER leftover (unmatched) tokens is the better match
// (`Pikachu GX` over `Pikachu & Zekrom GX` for `pikachu gx`). A small per-extra
// penalty on quality, so it only breaks quality ties — never overturns coverage.
export const EXTRA_TOKEN_PENALTY = 0.05;

// Selected-language bias: a match in the selected (non-English) language is
// slightly better evidence than the same tier in English. Kept tiny so it only
// breaks otherwise-equal ties — never lifts a weaker reading over a stronger
// one, and never makes English disappear.
export const SELECTED_LANG_BONUS = 0.03;

// Popularity contributes at most this, so it can only break a coverage+quality
// tie — never lift a weaker reading over a stronger one.
export const PRIOR_BONUS_CAP = 0.9;
const PRIOR_REF = 400;
// Reuse the collator: equal-score cohorts can contain thousands of printings,
// and constructing numeric collation options inside every comparison is slow.
const PRINTING_ID_COLLATOR = new Intl.Collator('en', { numeric: true });

// Literal short mechanics (ex / gx / v) stay exact-only. An unfinished trailing
// name/set word can add quality after independent name evidence, never coverage.
export const SHORT_TOKEN_MAX = 2;

// A typo may only COUNT toward coverage when it changes at most this fraction of
// the typed characters. `pakia`→Palkia (1/5) and long two-edit typos
// (`charizard`, 2.5/9) qualify; `palkia`→Pikachu (2.5/6 ≈ 0.42) does not — that
// is a different word, not a typo. Candidate generation still uses the full
// fuzzy cap (recall), so this only stops accidental low-quality matches from
// inflating coverage. Kept as a ratio so it is length-independent.
export const TYPO_COVER_RATIO = 0.34;

function priorBonus(prior) {
  const count = Math.max(1, Number(prior) || 1);
  return Math.min(PRIOR_BONUS_CAP, Math.log1p(count) / Math.log1p(PRIOR_REF) * PRIOR_BONUS_CAP);
}

/** Active search vocabularies: selected language + English (deduped). */
export function activeLanguages(lang) {
  const selected = String(lang || 'en').toLowerCase();
  return selected === 'en' ? ['en'] : [selected, 'en'];
}

/** Split a display string into normalized word tokens, merging possessive 's. */
export function nameTokens(display) {
  const words = String(display || '')
    .split(/[^\p{L}\p{N}]+/u)
    .filter(Boolean)
    .map((word) => compactQuery(word))
    .filter(Boolean);
  const merged = [];
  for (const word of words) {
    if (word === 's' && merged.length) {
      const head = merged.pop();
      // A one-letter head is reachable only as its own word: short tokens stay
      // exact-only below, so `N's Plan` must also expose `n` or the card never
      // answers `n black`. Longer heads keep their prefix reading.
      if (head.length === 1) {
        merged.push(head);
      }
      merged.push(`${head}s`);
      continue;
    }
    merged.push(word);
  }
  return merged;
}

// --- Typed vocabulary recognition (additive; never consumes a token) ---------
// Every curated vocabulary the old resolver/parseTypedQuery owned becomes a
// TYPED interpretation of a query token, carried alongside its always-present
// name reading. Recognition only ADDS evidence — an ambiguous term (`legend`,
// `sl`) keeps every plausible reading and coverage/quality resolves it (§12),
// so we never re-commit early the way the old branch router did.

// Canonical rarity keys the rarity filter understands (secret, ultra, holo, …).
const RARITY_CANON = new Set([...RARITY_ALIAS_COMPACT.values(), ...RARITY_PHRASE_COMPACT.values()]);
// Artist recognition: an exact illustrator name or last-name row → identity.
const ARTIST_BY_COMPACT = new Map();
for (const row of ARTIST_POOL) {
  if (row.compact && !ARTIST_BY_COMPACT.has(row.compact)) {
    ARTIST_BY_COMPACT.set(row.compact, { display: row.display, slug: row.slug || '' });
  }
}

/** A set (or era) reading of a token, in the shape tokenEvidence checks. */
function setInterp(raw, compact, alias, kind = 'alias') {
  return {
    field: 'set',
    kind,
    canonical: alias.setNames[0],
    setToken: {
      token: raw,
      compact,
      eraId: alias.eraId || '',
      setNames: alias.setNames,
      needles: alias.needles || [compact],
      prefix: false,
      slug: alias.slug || '',
    },
  };
}

/** True when a compact set title carries one of the era's official expansion names. */
function isEraExpansion(compactSet, needles) {
  for (const needle of needles || []) {
    if (compactSet === needle || (needle.length >= 4 && compactSet.includes(needle))) {
      return true;
    }
  }
  return false;
}

/** Typed interpretations for one token, beyond its always-present name reading. */
function tokenInterps(raw, compact) {
  const interps = [];
  const rarityAlias = RARITY_ALIAS_COMPACT.get(compact);
  if (rarityAlias) {
    interps.push({ field: 'rarity', kind: 'alias', canonical: rarityAlias });
  } else if (RARITY_CANON.has(compact)) {
    interps.push({ field: 'rarity', kind: 'word', canonical: compact });
  }
  const art = ART_ALIAS_COMPACT.get(compact);
  if (art) {
    interps.push({ field: 'art', kind: 'alias', canonical: art });
  }
  const setAlias = compact.length >= 2 ? exactSetAlias(raw) || eraWordAlias(raw) : null;
  if (setAlias?.setNames?.length) {
    interps.push(setInterp(raw, compact, setAlias));
  }
  const number = parseCollectorWord(raw);
  if (number) {
    interps.push({ field: 'number', kind: 'collector', canonical: number.token, numberToken: number });
  }
  const artist = ARTIST_BY_COMPACT.get(compact);
  if (artist) {
    interps.push({ field: 'artist', kind: 'exact', canonical: artist.display, slug: artist.slug });
  }
  return interps;
}

/** Non-destructive tokenization: keep every token's raw + normalized form plus
 * its typed interpretations (name is implicit; extras come from vocabulary). */
export function tokenizeQuery(raw) {
  const text = String(raw || '').trim();
  const tokens = [];
  for (const word of text.split(/\s+/).filter(Boolean)) {
    const compact = compactQuery(word);
    if (compact) {
      tokens.push({ raw: word, compact, interps: tokenInterps(word, compact) });
    }
  }
  // Multi-word rarity/art phrases (`secret rare`, `full art`) add a shared
  // interpretation to the spanned tokens without consuming them (§5).
  for (let i = 0; i + 1 < tokens.length; i += 1) {
    const canon = RARITY_PHRASE_COMPACT.get(compactQuery(`${tokens[i].raw} ${tokens[i + 1].raw}`));
    if (canon) {
      const field = canon === 'illustration' ? 'art' : 'rarity';
      tokens[i].interps.push({ field, kind: 'phrase', canonical: canon });
      tokens[i + 1].interps.push({ field, kind: 'phrase', canonical: canon });
    }
  }
  // Era names: every word of a spelled-out era (`sun moon`, `black and white`)
  // is evidence for the block, its `and` included; a generic half (`n black`)
  // is too when no neighbour claims it for a card name or another set title.
  const words = tokens.map((token) => token.raw);
  for (let i = 0; i < tokens.length; i += 1) {
    const phrase = eraPhraseAt(words, i);
    const era = phrase?.era || eraHalfAt(words, i);
    if (!era) {
      continue;
    }
    const count = phrase?.count || 1;
    for (const token of tokens.slice(i, i + count)) {
      if (!token.interps.some((interp) => interp.field === 'set' && interp.setToken?.eraId === era.eraId)) {
        token.interps.push(setInterp(
          words.slice(i, i + count).join(' '), compactQuery(era.eraId), era, phrase ? 'phrase' : 'half',
        ));
      }
    }
    i += count - 1;
  }
  return { raw: text, tokens };
}

// --- Derived doc index --------------------------------------------------------
// Each vocab row becomes a doc whose textual evidence is language-scoped:
//   langText: { en: { name:[tokens], set:[tokens], ... }, it: {...}, ... }
// Local vocab is English-only, so local docs carry only `en`. A hydrated Meili
// printing (docFromPrinting) adds the selected language from localized_*.

function makeNameDoc(row) {
  const display = row.display;
  return {
    kind: 'name',
    display,
    compact: row.compact || compactQuery(display),
    prior: Math.max(1, Number(row.prior) || 1),
    slug: row.slug || '',
    langText: { en: { name: nameTokens(display) } },
  };
}

const NAME_DOCS = NAME_POOL.map(makeNameDoc);
const NAME_DOC_INDEX = new Map(NAME_DOCS.map((doc, index) => [doc.compact, index]));
const SET_DOCS = SET_POOL.map((row) => ({
  kind: 'set',
  display: row.display,
  compact: row.compact || compactQuery(row.display),
  prior: Math.max(1, Number(row.prior) || 1),
  slug: row.slug || '',
  bucket: printBucket(row.nationality),
  langText: { en: { set: nameTokens(row.display) } },
}));
const ARTIST_DOCS = ARTIST_POOL.map((row) => ({
  kind: 'artist',
  display: row.display,
  compact: row.compact || compactQuery(row.display),
  prior: Math.max(1, Number(row.prior) || 1),
  slug: row.slug || '',
  langText: { en: { artist: nameTokens(row.display) } },
}));

// Inverted token index over English name docs: token -> doc indices. Exact +
// prefix lookups avoid the 10k full scan; fuzzy scans the ~3.7k distinct token
// vocab. Localized candidate generation is the server's job (it matches in the
// selected language and hydrates rows); this index is the deterministic local
// English layer.
const NAME_TOKEN_TO_DOCS = new Map();
for (let i = 0; i < NAME_DOCS.length; i += 1) {
  for (const token of new Set(NAME_DOCS[i].langText.en.name)) {
    let list = NAME_TOKEN_TO_DOCS.get(token);
    if (!list) {
      list = [];
      NAME_TOKEN_TO_DOCS.set(token, list);
    }
    list.push(i);
  }
}
const NAME_TOKEN_LIST = [...NAME_TOKEN_TO_DOCS.keys()].sort();

/** Sorted-vocab prefix range: tokens that start with `prefix`. */
function tokensWithPrefix(prefix) {
  if (!prefix) {
    return [];
  }
  let lo = 0;
  let hi = NAME_TOKEN_LIST.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (NAME_TOKEN_LIST[mid] < prefix) {
      lo = mid + 1;
    } else {
      hi = mid;
    }
  }
  const out = [];
  for (let i = lo; i < NAME_TOKEN_LIST.length && NAME_TOKEN_LIST[i].startsWith(prefix); i += 1) {
    out.push(NAME_TOKEN_LIST[i]);
    if (out.length >= 400) {
      break;
    }
  }
  return out;
}

/** Distinct name tokens within edit-distance cap of `token` (bounded fuzzy). */
function tokensWithinDistance(token, cap) {
  const out = [];
  const band = Math.ceil(cap) + 1;
  for (const candidate of NAME_TOKEN_LIST) {
    if (Math.abs(candidate.length - token.length) > band) {
      continue;
    }
    const distance = prefixEditDistance(token, candidate);
    if (distance <= cap + 1e-9) {
      out.push({ token: candidate, distance });
    }
  }
  return out;
}

// --- Per-token, per-field evidence -------------------------------------------

/** Best evidence one query token draws from one list of field tokens. */
function fieldEvidence(compact, fieldTokens, tiers, { allowShortPrefix = false, maxTypoDistance = Infinity } = {}) {
  if (!fieldTokens || !fieldTokens.length) {
    return null;
  }
  const short = compact.length <= SHORT_TOKEN_MAX;
  let best = null;
  const consider = (quality, distance, via, matchedToken) => {
    if (!best || quality > best.quality || (quality === best.quality && distance < best.distance)) {
      best = { quality, distance, via, matchedToken };
    }
  };
  for (const fieldToken of fieldTokens) {
    if (fieldToken === compact) {
      consider(tiers.exact, 0, `${tiers.name}-exact`, fieldToken);
    }
  }
  if (best && best.quality >= tiers.exact) {
    return best; // exact is the ceiling for this field.
  }
  if (short && !allowShortPrefix) {
    return best; // short tokens: exact lexical evidence only, no expansion.
  }
  if (tiers.prefix) {
    for (const fieldToken of fieldTokens) {
      if (fieldToken.length > compact.length && fieldToken.startsWith(compact)) {
        const extra = fieldToken.length - compact.length;
        // One or two letters cannot distinguish a short set word from a long
        // one. Equal context strength avoids preferring EX/Expansion merely
        // because fewer letters remain than in Evolutions.
        consider(short ? tiers.prefix : tiers.prefix / (1 + 0.03 * extra),
          extra, `${tiers.name}-prefix`, fieldToken);
      }
    }
  }
  if (!short && tiers.typo) {
    const cap = maxDistance(compact.length);
    if (cap > 0) {
      let bestDistance = Infinity;
      let matchedToken = '';
      for (const fieldToken of fieldTokens) {
        if (Math.abs(fieldToken.length - compact.length) > Math.ceil(cap) + 1) {
          continue;
        }
        const distance = prefixEditDistance(compact, fieldToken);
        if (distance <= cap + 1e-9 && distance < bestDistance) {
          bestDistance = distance;
          matchedToken = fieldToken;
        }
      }
      // Only a real typo (few edits per typed char) counts toward coverage.
      if (bestDistance !== Infinity && bestDistance <= compact.length * TYPO_COVER_RATIO + 1e-9
        && bestDistance <= maxTypoDistance + 1e-9) {
        // The compact-name ranker's exponential likelihood is much too steep
        // for this bounded quality tiebreak: one transpose used to reduce a
        // name to 0.06, below a broad set prefix. Keep the existing acceptance
        // cap, then measure how much of this token's spelling is preserved.
        consider(tiers.typo * (1 - bestDistance / compact.length), bestDistance,
          `${tiers.name}-typo`, matchedToken);
      }
    }
  }
  return best;
}

const NAME_TIERS = { name: 'name', exact: Q_NAME_EXACT, prefix: Q_NAME_PREFIX, typo: Q_NAME_TYPO };
const SET_TIERS = { name: 'set', exact: Q_SET_EXACT, prefix: Q_SET_PREFIX, typo: Q_SET_TYPO };
const ARTIST_TIERS = { name: 'artist', exact: Q_ARTIST_EXACT, prefix: Q_ARTIST_PREFIX, typo: Q_ARTIST_TYPO };

// Reuse the established compact-name pool for accepted lexical recoveries.
// This is particularly important when spaces disappeared from a multiword
// identity, or the word-token coverage ratio is tighter than the pool's cap.
// Only its winning identity may provide this evidence; unrelated fuzzy names
// cannot manufacture another covered token from a broad set/artist match.
const recoveredNameCache = new Map();
const recoveredArtistCache = new Map();
function recoveredName(token) {
  if (token.compact.length <= SHORT_TOKEN_MAX || token.interps?.length) return null;
  if (!recoveredNameCache.has(token.compact)) {
    const best = rankNames(token.compact)[0];
    recoveredNameCache.set(token.compact, best?.withinCap ? best : null);
    if (recoveredNameCache.size > 256) recoveredNameCache.delete(recoveredNameCache.keys().next().value);
  }
  return recoveredNameCache.get(token.compact);
}

// A spaced illustrator is scored word by word. The pool also stores the joined
// compact (`tomokazukomiya`), which the resolver accepts and the word matcher
// never sees. Only that full-name row counts: last-name compacts stay on the
// per-word path, so `switch` cannot become Kouki Saitou.
function recoveredArtist(token) {
  const compact = token.compact;
  if (compact.length < 8) return null;
  if (!recoveredArtistCache.has(compact)) {
    const hit = rankNames(compact, ARTIST_POOL).find((row) => {
      const words = nameTokens(row.display);
      const joined = compactQuery(row.display);
      return row.withinCap && words.length >= 2 && row.compact === joined
        && Math.abs(joined.length - compact.length) <= Math.ceil(maxDistance(compact.length)) + 1
        && (row.distance === 0 || (row.distance <= 1
          && row.distance <= compact.length * TYPO_COVER_RATIO + 1e-9));
    }) || null;
    recoveredArtistCache.set(compact, hit);
    if (recoveredArtistCache.size > 256) recoveredArtistCache.delete(recoveredArtistCache.keys().next().value);
  }
  return recoveredArtistCache.get(compact);
}

/**
 * Best evidence a single query token can draw from one doc, across the active
 * languages. Name tokens beat metadata; a selected-language hit earns a small
 * bias over English. Returns `{ quality, distance, via, lang }` or null.
 */
export function tokenEvidence(token, doc, langs = ['en'], {
  allowShortSetPrefix = false, shortNamePrefixTokens = null,
} = {}) {
  const compact = token.compact;
  if (!compact) {
    return null;
  }
  let best = null;
  const consider = (evidence, lang) => {
    if (!evidence) {
      return;
    }
    const boosted = lang !== 'en' ? evidence.quality * (1 + SELECTED_LANG_BONUS) : evidence.quality;
    if (!best || boosted > best.quality || (boosted === best.quality && evidence.distance < best.distance)) {
      best = {
        quality: boosted,
        distance: evidence.distance,
        via: evidence.via,
        canonical: evidence.canonical || '',
        matchedToken: evidence.matchedToken || '',
        ...(evidence.matchedTokens ? { matchedTokens: evidence.matchedTokens } : {}),
        ...(allowShortSetPrefix && compact.length <= SHORT_TOKEN_MAX
          && ['set-prefix', 'name-prefix'].includes(evidence.via)
          ? { countsForCoverage: false } : {}),
        lang,
      };
    }
  };
  for (const lang of langs) {
    const text = doc.langText?.[lang];
    if (!text) {
      continue;
    }
    const nameEvidence = fieldEvidence(compact, text.name, NAME_TIERS);
    consider(nameEvidence, lang);
    // A typed `mega` names the XY Mega titles by their leading `M` (`M Rayquaza EX`).
    if (compact === 'mega' && text.name?.[0] === 'm') {
      consider({ quality: Q_NAME_EXACT, distance: 0, via: 'name-exact', matchedToken: 'm' }, lang);
    }
    if (shortNamePrefixTokens) {
      const namePrefix = fieldEvidence(compact, shortNamePrefixTokens.get(lang),
        { ...NAME_TIERS, prefix: Q_NAME_SHORT_PREFIX }, { allowShortPrefix: true });
      if (namePrefix?.via === 'name-prefix') {
        const setPrefix = fieldEvidence(compact, text.set, SET_TIERS, { allowShortPrefix: true });
        // Converging readings refine quality without counting the token twice.
        consider({ ...namePrefix, quality: namePrefix.quality
          + (setPrefix?.via === 'set-prefix' ? setPrefix.quality : 0) }, lang);
      }
    }
    if (lang === 'en' && !nameEvidence && text.name?.length) {
      const recovered = recoveredName(token);
      const matchedTokens = recovered ? nameTokens(recovered.display) : [];
      const matches = matchedTokens.length && text.name.some((_, index) => (
        matchedTokens.every((word, offset) => text.name[index + offset] === word)
      ));
      if (matches) {
        consider({ quality: recovered.compact === compact ? Q_NAME_EXACT
          : recovered.compact.startsWith(compact) ? Q_NAME_PREFIX
          : Q_NAME_TYPO * (1 - recovered.distance / compact.length),
        distance: recovered.distance, via: 'name-pool', canonical: recovered.display,
        matchedToken: matchedTokens[0], matchedTokens }, lang);
      }
    }
    if (!best || best.quality < Q_SET_EXACT) {
      consider(fieldEvidence(compact, text.set, SET_TIERS, { allowShortPrefix: allowShortSetPrefix }), lang);
    }
    // A lone letter is a card name (`N`), never an illustrator's initial (`N-DESIGN Inc.`).
    if (compact.length > 1 && (!best || best.quality < Q_ARTIST_EXACT)) {
      // One edit only. Two edits still fits the 0.34 cover ratio on a short
      // token (`switch` → Saitou) and would mark the wrong illustrator.
      consider(fieldEvidence(compact, text.artist, ARTIST_TIERS, { maxTypoDistance: 1 }), lang);
    }
    if (lang === 'en' && (!best || best.quality < Q_ARTIST_EXACT)) {
      const recovered = recoveredArtist(token);
      const words = recovered ? nameTokens(recovered.display) : [];
      if (words.length >= 2 && words.every((word) => text.artist?.includes(word))) {
        const distance = recovered.distance;
        consider({
          quality: distance === 0 ? Q_ARTIST_EXACT
            : Q_ARTIST_TYPO * (1 - distance / compact.length),
          distance,
          via: distance === 0 ? 'artist-joined' : 'artist-joined-typo',
          canonical: recovered.display,
          matchedToken: words[0],
          matchedTokens: words,
        }, lang);
      }
    }
    const number = text.number;
    if (number && (!best || best.quality < Q_NUMBER)
      && (number === compact || (compact.length >= 2 && number.startsWith(compact)))) {
      consider({ quality: Q_NUMBER, distance: 0, via: 'number' }, lang);
    }
    const rarity = text.rarity;
    if (rarity && (!best || best.quality < Q_RARITY) && rarity === compact) {
      consider({ quality: Q_RARITY, distance: 0, via: 'rarity' }, lang);
    }
  }
  // Typed vocabulary evidence: rarity/art/set/collector aliases matched against
  // the hydrated printing through the SAME authoritative filters the legacy
  // path used, so semantics are identical. Each interpretation is considered
  // independently (never one erasing another — §12); applies only to hydrated
  // rows (doc.raw), since local name/artist docs have no such fields.
  if (doc.raw && token.interps?.length) {
    for (const interp of token.interps) {
      if (interp.field === 'rarity' && (!best || best.quality < Q_RARITY)
        && printingMatchesRarityFilter(doc.raw, { rarityTokens: [{ rarity: interp.canonical }] })) {
        consider({ quality: Q_RARITY, distance: 0, via: `rarity-${interp.kind}`, canonical: interp.canonical }, 'en');
      }
      if (interp.field === 'art' && (!best || best.quality < Q_ART)
        && printingMatchesArtFilter(doc.raw, { artTokens: [{ art: interp.canonical }] })) {
        consider({ quality: Q_ART, distance: 0, via: `art-${interp.kind}`, canonical: interp.canonical }, 'en');
      }
      if (interp.field === 'set' && (!best || best.quality < Q_SET_EXACT)
        && printingMatchesSetFilter(doc.raw, {
          setTokens: [interp.setToken],
          eras: interp.setToken.eraId ? [interp.setToken.eraId] : [],
        })) {
        // Era-wide alias hits (e.g. `151` matching sibling Scarlet & Violet sets like
        // Obsidian Flames or TCG Classic) stay below a literal `set-exact` hit on the
        // named set itself so `Charizard 151` always puts actual 151 printings first.
        // An era's own expansions then stay above its reprint products (World
        // Championship decks, half decks), which would otherwise fill `n bw`.
        const compactSet = compactQuery(doc.raw.set || doc.raw.set_name);
        const exactSet = compactSet === interp.setToken.compact;
        const quality = exactSet || !interp.setToken.eraId ? Q_SET_EXACT
          : isEraExpansion(compactSet, interp.setToken.needles) ? Q_SET_ERA : Q_SET_ERA_PRODUCT;
        consider({ quality, distance: 0, via: 'set-alias', canonical: interp.canonical }, 'en');
      }
      if (interp.field === 'number' && (!best || best.quality < Q_COLLECTOR)
        && printingMatchesNumberFilter(doc.raw, { numberTokens: [interp.numberToken] })) {
        consider({ quality: Q_COLLECTOR, distance: 0, via: 'number-collector', canonical: interp.canonical }, 'en');
      }
    }
  }
  return best;
}

/**
 * Score one doc against tokenized query. coverage counts tokens with ANY
 * substantive evidence; quality sums the best per-token evidence, including
 * an anchored unfinished short set prefix; prior is a bounded nudge.
 */
export function scoreEntry(tokens, doc, langs = ['en']) {
  let coverage = 0;
  let quality = 0;
  let distance = 0;
  const perToken = [];
  const evidenceByToken = tokens.map((token) => tokenEvidence(token, doc, langs));
  const tail = tokens[tokens.length - 1];
  if (tail && tail.compact.length <= SHORT_TOKEN_MAX && !isModifierWord(tail.raw)
    && evidenceByToken.some((evidence, index) => index < tokens.length - 1
      && tokens[index].compact.length > SHORT_TOKEN_MAX && evidence?.via.startsWith('name-'))) {
    // A short suffix can complete both a name (`e` -> EX) and a set
    // (`e` -> Evolutions). Exclude already-matched name words: `palkia p`
    // must still distinguish Plasma rather than reusing Palkia as evidence.
    // Neither broad prefix earns coverage or becomes a hard mechanic filter.
    const shortNamePrefixTokens = new Map(langs.map((lang) => {
      // Check each language independently: a selected-language winner must
      // not leave the equivalent English anchor available to match again.
      const matched = new Set(tokens.slice(0, -1)
        .map((token) => tokenEvidence(token, doc, [lang]))
        .filter((evidence) => evidence?.via.startsWith('name-'))
        .flatMap((evidence) => evidence.matchedTokens || [evidence.matchedToken]));
      return [lang, (doc.langText?.[lang]?.name || []).filter((word) => !matched.has(word)
        && (matched.size > 0 || (lang === 'en' && isModifierWord(word))))];
    }));
    evidenceByToken[tokens.length - 1] = tokenEvidence(tail, doc, langs,
      { allowShortSetPrefix: true, shortNamePrefixTokens });
  }
  for (let index = 0; index < tokens.length; index += 1) {
    const token = tokens[index];
    const evidence = evidenceByToken[index];
    if (evidence) {
      coverage += evidence.countsForCoverage === false ? 0 : 1;
      quality += evidence.quality;
      distance += evidence.distance;
      perToken.push({ token: token.raw, ...evidence });
    } else {
      perToken.push({ token: token.raw, quality: 0, distance: Infinity, via: 'none', lang: '' });
    }
  }
  // Tight-match preference: penalize leftover name tokens (per the tightest
  // active-language name), so a full-name match beats a longer partial one.
  const matchedNames = new Map();
  for (const evidence of perToken) {
    if (evidence.via.startsWith('name-') && evidence.matchedToken) {
      if (!matchedNames.has(evidence.lang)) {
        matchedNames.set(evidence.lang, new Set());
      }
      for (const name of evidence.matchedTokens || [evidence.matchedToken]) {
        matchedNames.get(evidence.lang).add(name);
      }
    }
  }
  let extraTokens = Infinity;
  for (const lang of langs) {
    const names = doc.langText?.[lang]?.name;
    // An untranslated query's English name match must not borrow a shorter
    // localized title that contributed no name evidence. Metadata-only rows
    // may still use the tightest available title for their fallback penalty.
    if (names && names.length && (!matchedNames.size || matchedNames.has(lang))) {
      // Set/artist/rarity/number evidence cannot cover an untyped name word.
      // Repeated query words also cannot cover the same name word twice.
      const unmatched = new Set(names).size - (matchedNames.get(lang)?.size || 0);
      extraTokens = Math.min(extraTokens, Math.max(0, unmatched));
    }
  }
  if (!Number.isFinite(extraTokens)) {
    extraTokens = 0;
  }
  quality -= EXTRA_TOKEN_PENALTY * extraTokens;
  const score = coverage * COVERAGE_UNIT + quality * QUALITY_UNIT + priorBonus(doc.prior);
  return { score, coverage, quality, distance, perToken, extraTokens };
}

// --- Candidate generation + ranking ------------------------------------------

/** Union of English name docs any token can plausibly reach (exact/prefix/typo). */
function candidateNameDocs(tokens) {
  const seen = new Set();
  for (const token of tokens) {
    const compact = token.compact;
    if (!compact) {
      continue;
    }
    const recovered = recoveredName(token);
    const recoveredIndex = recovered ? NAME_DOC_INDEX.get(recovered.compact) : undefined;
    if (recoveredIndex !== undefined) seen.add(recoveredIndex);
    for (const index of NAME_TOKEN_TO_DOCS.get(compact) || []) {
      seen.add(index);
    }
    if (compact.length > SHORT_TOKEN_MAX) {
      for (const prefixToken of tokensWithPrefix(compact)) {
        for (const index of NAME_TOKEN_TO_DOCS.get(prefixToken) || []) {
          seen.add(index);
        }
      }
      const cap = maxDistance(compact.length);
      if (cap > 0) {
        for (const hit of tokensWithinDistance(compact, cap)) {
          for (const index of NAME_TOKEN_TO_DOCS.get(hit.token) || []) {
            seen.add(index);
          }
        }
      }
    }
  }
  return [...seen].map((index) => NAME_DOCS[index]);
}

function compareScored(left, right) {
  return right.score - left.score
    || left.compact.length - right.compact.length
    || left.display.localeCompare(right.display);
}

/**
 * Rank the local (English) name vocabulary for a free-text query with the one
 * model. Drop-in for rankNames on NAME_POOL: rows carry { display, compact,
 * prior, score, coverage, distance, withinCap } so group ordering still works.
 * `lang` is accepted for API symmetry; local docs are English, so localized
 * evidence comes from scoreGroups over hydrated rows, not from here.
 */
export function rankFreeText(query, { limit = 48, lang = 'en' } = {}) {
  const { tokens } = tokenizeQuery(query);
  if (!tokens.length) {
    return [];
  }
  const langs = activeLanguages(lang);
  const docs = candidateNameDocs(tokens);
  const ranked = [];
  for (const doc of docs) {
    const scored = scoreEntry(tokens, doc, langs);
    if (scored.coverage === 0) {
      continue;
    }
    ranked.push({
      display: doc.display,
      compact: doc.compact,
      prior: doc.prior,
      kind: 'name',
      slug: '',
      score: scored.score,
      coverage: scored.coverage,
      quality: scored.quality,
      distance: scored.distance,
      withinCap: true,
    });
  }
  ranked.sort(compareScored);
  return ranked.slice(0, Math.max(1, Number(limit) || 48));
}

/** Supplemental name lookups for mixed queries. Keep raw/full-name retrieval
 * and add both the scorer's readings and independent local-pool anchors, so
 * reordered/repeated metadata cannot turn the only lookup into a sealed SKU. */
export function hydrationNameCandidates(query, { lang = 'en' } = {}) {
  const { tokens } = tokenizeQuery(query);
  const selected = String(lang).toLowerCase();
  const anchors = tokens.filter((token) => !isModifierWord(token.raw))
    .map(recoveredName).filter((row) => row && (selected === 'en' || row.distance === 0));
  const readings = rankFreeText(query, { lang, limit: 6 })
    .filter((row) => selected === 'en' || row.distance === 0);
  return [...readings, ...anchors];
}

/** A confident name anchor followed by an unfinished 1–3 letter set word.
 * Retrieval adds that name's printings, rather than choosing one ambiguous
 * artist/set hypothesis or hydrating every matching expansion. */
export function earlySetPrefixName(query, { lang = 'en' } = {}) {
  const { tokens } = tokenizeQuery(query);
  const tail = tokens[tokens.length - 1];
  if (tokens.length < 2 || !tail || tail.compact.length > 3 || isModifierWord(tail.raw)
    || isModifierWord(tokens.slice(-2).map((token) => token.raw).join(' '))
    || !SET_DOCS.some((doc) => doc.langText.en.set.some((word) => word.startsWith(tail.compact)))) {
    return '';
  }
  const anchorTokens = tokens.slice(0, -1);
  const anchor = anchorTokens.map((token) => token.raw).join(' ');
  const best = rankFreeText(anchor, { limit: 1 })[0];
  // The local name pool is English. Let server-authoritative localized
  // retrieval handle non-English spellings instead of inventing an English
  // correction (`Glurak` must not hydrate `Golurk` while German is selected).
  if (String(lang).toLowerCase() !== 'en' && best?.distance !== 0) return '';
  return best?.coverage === anchorTokens.length ? best.display : '';
}

/** Map a hydrated Meili printing into the shared, language-tagged doc shape. */
export function docFromPrinting(printing = {}, { lang = 'en' } = {}) {
  const display = printing.name || '';
  const set = printing.set_name || printing.set || printing.expansion_name || '';
  const number = compactQuery(printing.collector_number || printing.number || printing.card_number || '');
  const langText = {
    en: {
      name: nameTokens(display),
      set: nameTokens(set),
      artist: nameTokens(printing.artist || ''),
      number,
      rarity: compactQuery(printing.rarity || ''),
    },
  };
  const selected = String(lang || 'en').toLowerCase();
  // Localized_* fields are language-tainted cache data: they hold whatever
  // language the row was last fetched under. Trust them only when the row was
  // stamped with the active language (see rememberSuggestGroups). An unstamped
  // row (legacy path) is trusted too, but a row stamped for a DIFFERENT
  // language is ignored — this also drops a stale cross-language response.
  const rowLang = String(printing.search_lang || '').toLowerCase();
  const langMatches = !rowLang || rowLang === selected;
  if (selected !== 'en' && langMatches) {
    const localizedName = printing.localized_name || printing.localizedName || '';
    const localizedSet = printing.localized_set || printing.localizedSet || '';
    const localizedRarity = printing.localized_rarity || printing.localizedRarity || '';
    if (localizedName || localizedSet || localizedRarity) {
      langText[selected] = {
        name: nameTokens(localizedName),
        set: nameTokens(localizedSet),
        number,
        rarity: compactQuery(localizedRarity),
      };
    }
  }
  return {
    kind: 'printing',
    display,
    compact: compactQuery(display),
    prior: Math.max(1, Number(printing.prior) || 1),
    id: String(printing.id || printing.card_id || ''),
    bucket: printBucket(printing.nationality) || (set ? printBucket(expansionNationality(set)) : 'unknown'),
    langText,
    // Raw row for the authoritative rarity/art/set/collector filters (typed
    // evidence reuses the legacy matchers rather than re-implementing them).
    raw: printing,
  };
}

/**
 * Score every printing with the unified model under active languages, then
 * rebuild adjacent same-name groups without changing the global row order.
 * A group's best printing never promotes weaker siblings ahead of another
 * group's stronger printing. This is where localized rows enter ranking,
 * with the SAME token model — deterministically, independent of arrival order.
 */
export function scoreGroups(query, groups, { lang = 'en', minCoverage = 1 } = {}) {
  const { tokens } = tokenizeQuery(query);
  const langs = activeLanguages(lang);
  const scoreByName = new Map();
  const scored = [];
  for (const group of groups || []) {
    const key = compactQuery(group.name);
    const printings = group.printings || [];
    const rows = printings.length
      ? printings.map((printing) => ({
          group,
          printing,
          nameLength: key.length,
          id: String(printing.id || printing.card_id || ''),
          result: scoreEntry(tokens, docFromPrinting(printing, { lang }), langs),
        }))
      : [{ group, printing: null, nameLength: key.length, id: '',
          result: scoreEntry(tokens, makeNameDoc({ display: group.name, prior: 1 }), langs) }];
    for (const row of rows) {
      if (row.result.coverage < minCoverage) {
        continue;
      }
      scoreByName.set(key, Math.max(scoreByName.get(key) ?? -Infinity, row.result.score));
      scored.push(row);
    }
  }
  scored.sort((a, b) => (
    b.result.score - a.result.score
    || a.nameLength - b.nameLength
    || String(a.group.name || '').localeCompare(String(b.group.name || ''))
    || PRINTING_ID_COLLATOR.compare(a.id, b.id)
    || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0)
  ));
  const ordered = [];
  for (const row of scored) {
    const last = ordered[ordered.length - 1];
    if (row.printing && last && last.name === row.group.name) {
      last.printings.push(row.printing);
    } else {
      ordered.push({ ...row.group, printings: row.printing ? [row.printing] : [] });
    }
  }
  return { groups: ordered, scoreByName };
}

/**
 * Debug/test-only: human-readable explanation of why a display (or a hydrated
 * printing) scores as it does for a query, in the active languages.
 */
export function explainQuery(query, target, { lang = 'en' } = {}) {
  const { tokens } = tokenizeQuery(query);
  const langs = activeLanguages(lang);
  const doc = typeof target === 'string'
    ? makeNameDoc({ display: target, prior: 1 })
    : docFromPrinting(target, { lang });
  const scored = scoreEntry(tokens, doc, langs);
  const lines = [typeof target === 'string' ? target : (target.name || ''), `  langs = [${langs.join(', ')}]`, ''];
  for (const row of scored.perToken) {
    lines.push(`  ${row.token}: via=${row.via}${row.canonical ? ` canonical="${row.canonical}"` : ''}`
      + `${row.lang ? ` lang=${row.lang}` : ''} quality=${row.quality.toFixed(3)}`
      + `${Number.isFinite(row.distance) ? ` distance=${row.distance}` : ''}`);
  }
  lines.push('');
  lines.push(`  coverage = ${scored.coverage}/${tokens.length}`);
  lines.push(`  quality  = ${scored.quality.toFixed(3)}`);
  lines.push(`  score    = ${scored.score.toFixed(3)}`);
  return { text: lines.join('\n'), ...scored };
}

export const __index = { NAME_DOCS, SET_DOCS, ARTIST_DOCS, NAME_TOKEN_LIST };
