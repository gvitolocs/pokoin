# Compact read encoding (`c1`)

> Status: implemented behind an opt-in; **nothing in `market/` requests it yet**.
> Encoder `pokoin-rust/crates/api-common/src/compact/`, browser decoder
> `market/src/compact.js`, dictionary route `GET /api/dictionary`.

Pokoin's big catalogue reads are hundreds of near-identical rows. The Destined
Rivals set page is **324 KB** of JSON for 244 cards, and
`/api/marketplace-artist-cards?artist=mitsuhiro-arita` is **822 KB** for 400.
Every row carries 42 keys, 13 of which are exact duplicates of another key in
the same row, and 6 of which are URLs sharing a long prefix.

`c1` is an **opt-in second representation** of those responses: the same bodies,
columnar, interned, and coded against a shared dictionary. The default
`application/json` body is untouched — it is a frozen contract shared with the
SPA and the CardVault apps.

---

## 1. What the payloads actually look like

`docs/handoff/compact-c1/analyze.py` over the captured fixtures, on the 244-row
`cards` table of the Destined Rivals set page:

```
== $.cards rows=244 cols=42 shapes=1
  id                   distinct= 244  ex="668126"
  card_id              distinct= 244  SAME=id
  set                  distinct=   1  ex="Destined Rivals"
  set_name             distinct=   1  SAME=set
  number               distinct= 244  ex="Gold Secret Rare | 244/182"
  card_number          distinct= 244  SAME=number
  rarity               distinct=   1  ex="Card"
  itemKind             distinct=   1  ex="single"
  canonicalPath        distinct= 244  ex="/marketplace/en/cards/668126/card-levincia-…"
  canonical_path       distinct= 244  SAME=canonicalPath
  artist               distinct= 143  ex="MARINA Chikazawa"
  illustrator          distinct= 143  SAME=artist
  imageUrl             distinct= 244  ex="/card-images/668126_levincia.jpg"
  previewImageUrl      distinct= 244  ex="/card-images/previews/668126_levincia.jpg"
  homepageImageUrl     distinct= 244  ex="/card-images/668126_levincia_homepage.webp"
  gridImageUrl         distinct= 244  SAME=imageUrl
  heroImageUrl         distinct= 244  SAME=imageUrl
  tileImageUrl         distinct= 244  SAME=homepageImageUrl
  …
```

Four kinds of waste, in order of how much they cost:

1. **Repeated keys.** 42 key names × 244 rows. ~700 bytes of key text per row.
2. **Alias columns.** `id`/`card_id`, `set`/`set_name`, `number`/`card_number`,
   `canonicalPath`/`canonical_path`, `artist`/`illustrator`,
   `artLayout`/`art_layout`, plus the camelCase/snake_case emoji pairs, plus
   `gridImageUrl`/`heroImageUrl`/`tileImageUrl` — stored twice or three times.
3. **Derived columns.** `previewImageUrl` and `homepageImageUrl` are
   `imageUrl` with a different directory and extension.
4. **Low-cardinality strings.** 1 distinct `set`, 1 `rarity`, 1 `itemKind`,
   2 `artLayout`, 143 `artist` over 244 rows.

The key observation for the design: **after prefix/suffix stripping, the whole
`*ImageUrl` family has the same residual array** (`668126_levincia`), which is
also the `id` column with a slug appended. So the win is not "columnar" by
itself — it is columnar *plus* cross-column deduplication.

---

## 2. Options considered

### 2.1 JSON + brotli/zstd alone (the baseline — already on)

Cloudflare compresses responses to visitors with gzip, Brotli or Zstandard
depending on `Accept-Encoding`, plan and compression rules
([Content compression](https://developers.cloudflare.com/speed/optimization/content/compression/)).
Brotli is the default preferred algorithm; Zstandard is a separate, Beta
setting ([Compression Rules settings](https://developers.cloudflare.com/rules/compression-rules/settings/)).
Origin-side, Cloudflare requests `br` or `gzip`, not zstd.

Measured on our fixtures (§4): brotli q11 already takes the 11 captured
responses from 1.95 MB to 98.8 KB, **−95.1%**. zstd 19 is slightly worse
(108.9 KB) on these bodies.

This is the floor, and it is a high floor. Any structural work has to justify
itself *on top of brotli*, not against raw JSON. The honest framing of §4 is
that `c1` buys another −33% after brotli — real, but an order of magnitude less
dramatic than the raw-size number suggests.

What brotli does **not** fix is the client side: `JSON.parse` still has to
materialise 244 objects with 42 keys each, and the SPA then walks them.
Structural optimization reduces both payload size and parsing overhead, which
is why it still matters on mobile
([columnar JSON trade-offs](https://dev.to/99tools/stop-sending-bloated-json-a-simple-optimization-every-developer-should-know-3eob)).

### 2.2 CBOR / MessagePack

Rejected. Two reasons.

**The size win is mostly the same win, and it evaporates under compression.**
MessagePack's advantage over JSON is mainly tighter scalars and length-prefixed
strings; the repeated keys are still there. Once gzip is on, the wire-size
benefit of switching to MessagePack drops from about 35% to roughly 10–15%
([JSON vs MessagePack](https://jsonic.io/guides/json-msgpack)). None of that
touches the alias/derived-column redundancy, which is where our bytes are.

**The decode win in a browser is unproven and library-dependent.** Native
`JSON.parse` is a tuned C++ fast path; a CBOR/MessagePack decoder in a browser
is JavaScript going through the JIT. The published benchmarks disagree with
each other and are nearly all author-run and Node-only:
[`cbor-x`'s own benchmark](https://github.com/kriszyp/cbor-x/blob/master/benchmark.md)
reports decode at 75,340 op/s vs `JSON.parse` at 17,720 op/s on clinical data
*with shared structures*, while
[`json-pack`'s own benchmark](https://github.com/jsonjoy-com/json-pack/blob/HEAD/src/msgpack/README.md)
has `JSON.parse` at ~224,616 ops/sec **beating** `@msgpack/msgpack` at
~196,799. An
[older measurement](https://news.ycombinator.com/item?id=4090831) on a 386 KB
payload had `msgpack.unpack` at 13 ms against `JSON.parse` at 4 ms.

Note what makes `cbor-x` fast in its own benchmark: *shared structures* — i.e.
hoisting the repeated record shape out of the rows. That is the actual
optimisation, and it does not require leaving JSON.

Also against: a binary body cannot be inspected in devtools, cannot be diffed
in a test fixture, and would need a decoder in the Flutter app too.

### 2.3 Columnar struct-of-arrays JSON + interning + dictionary codes (chosen)

Keep JSON as the container; change the *shape*. Pay `JSON.parse` once for a
small document, then rebuild rows in a tight JS loop.

A worked example of the floor on this technique: a DEV test found the
compressed columnar version about 7.7% smaller than the compressed row-based
one, because gzip's window does not always catch every repeated key across a
large array ([same source as above](https://dev.to/99tools/stop-sending-bloated-json-a-simple-optimization-every-developer-should-know-3eob)).
We measure −33.2% after brotli rather than −7.7%, because plain columnarisation
is only one of the five transforms (§3) and is not the biggest one.

### 2.4 Delta-encoded sorted ids

Included. `id` on a set page is `"668126"`, `"668127"`, … — canonical decimal
integer strings in near-sorted order. Stored as one integer plus deltas, with a
flag that turns them back into strings. The 244-row `id` column goes from ~2.4 KB
to ~500 B, and `card_id` is then a reference to it rather than a second copy.

The codec is strict about canonicality (no `"007"`, no `"+1"`, no whitespace,
nothing above 2^53−1) so `value.to_string()` is byte-identical to the original.

### 2.5 URL prefix tables

Included, and deliberately framed as a small win. Pokoin image and canonical
URLs share long heads (`https://cdn.pokoin.com/card-images/previews/`,
`/marketplace/en/cards/`). `c1` already hoists each column's common prefix and
suffix out of the column — that alone removes the per-row cost. The shared
table removes the remaining *per-column* cost (~20 bytes × ~8 URL columns ×
per response). It is worth having because the table is already being shipped
for the code tables, but it is not where the bytes come from, and §4 does not
claim otherwise.

### 2.6 Shared-dictionary compression (zstd dictionaries, `dcb`/`dcz`)

**Measured, then rejected for now.** This is the most attractive-sounding
option and the measurement is what settles it.

Compression Dictionary Transport is a real standard —
[RFC 9842](https://www.rfc-editor.org/rfc/rfc9842.html), September 2025,
Meenan (Google) and Weiss (Shopify) — which lets a designated response act as
an external dictionary for later ones, registering `dcb` (Brotli-based) and
`dcz` (Zstandard-based) content encodings negotiated with
[`Available-Dictionary`](https://developer.mozilla.org/docs/Web/HTTP/Reference/Headers/Available-Dictionary)
and `Use-As-Dictionary`. Cloudflare ships it as
[shared dictionaries](https://developers.cloudflare.com/speed/optimization/content/shared-dictionaries/),
over HTTPS only, requiring Chrome/Edge 130+ or another Chromium browser at that
version. The [Chromium docs](https://chromium.googlesource.com/chromium/src.git/+/main/docs/experiments/compression-dictionary-transport.md)
note the feature has been available experimentally since 117 and that the link
relation was spelled `dictionary` before M126; support is detectable with
`document.createElement('link').relList.supports('compression-dictionary')`.
Google reports it ready across Chromium browsers for
[Search](https://developer.chrome.com/blog/search-compression-dictionaries).
MDN marks it [not Baseline](https://developer.mozilla.org/docs/Web/HTTP/Reference/Headers/Available-Dictionary),
because it does not work in some of the most widely used browsers: Safari does
not support it, and the Firefox position is at best Technology Preview.

So: Chromium-only today, and a progressive enhancement everywhere else.

That would still be worth doing if the compression win were large. zstd's own
early benchmark on ~300-byte JSON records reports ratios going from ~1.33× to
~5.9–6.8× with a trained dictionary
([dictionary compression guide](https://www.mintlify.com/facebook/zstd/guides/dictionary-compression)).
But that is the *small record* case — gains are mostly in the first few KB, and
dictionaries only work within a family of similar documents.

Our payloads are 14 KB–822 KB, not 300 B. Measured, with one 110 KB dictionary
trained over all 11 fixtures and used to recompress them (§4):

| | all 11 fixtures | vs default+brotli |
| --- | --- | --- |
| default JSON + brotli q11 | 98.8 KB | — |
| default JSON + zstd 19 + shared dictionary (110 KB) | 94.6 KB | −4.3% |
| **c1 + brotli q11** | **66.0 KB** | **−33.2%** |

A **−4.3%** win, Chromium-only, for a 110 KB dictionary fetch, an extra
`Vary`/negotiation axis at the CDN, a dictionary-training step in the build, and
origin-side zstd that Cloudflare does not accept today. `c1` is 7× the benefit
with none of that. Not worth it at this size; revisit if Pokoin ever serves a
lot of genuinely small, highly similar documents (per-card offer rows, say) and
Safari ships support.

### 2.7 Just send fewer fields

Worth saying out loud: the cheapest fix for 13 duplicate columns is to stop
sending them. We cannot — the default JSON is a frozen contract with the
CardVault apps, which is exactly why `c1` is a second *representation* rather
than a change to the first. `c1` is the mechanism that makes the duplicates
free without renegotiating the contract.

---

## 3. The chosen design

Five transforms, applied generically to any response body — not per route. One
code path serves every target route, which is what makes "decodes back to the
default JSON exactly" testable.

```
{ "c1": 1, "dict": "1", "b": <skeleton>, "t": [<table>, …] }
```

`b` is the original JSON with every array worth columnarising replaced by a
`{"$c1": <index>}` placeholder. An object in the source that happens to carry a
`$c1`-prefixed key is wrapped as `{"$c1x": {…}}`, so the placeholder can never
be confused with real data.

```
{ "n": <rows>, "k": ["id", …], "c": [<column>, …] }   // array of objects
{ "n": <len>,  "c": [<column>] }                      // array of scalars
```

Row `i` is rebuilt by inserting `k[j] -> column[j][i]` in column order, which is
each row's own key order — the encoder only builds a table when every row's key
sequence is a subsequence of `k`, and leaves the array alone otherwise. **Key
order is part of the frozen contract**, so the tests compare serialised strings,
not deep equality.

A column is an object with codec `c` plus modifiers:

| field | meaning |
| --- | --- |
| `m` | presence mask (`0`/`1` per row); omitted when every row has the key |
| `ns` | the decoded integers are decimal strings (`668126` → `"668126"`) |
| `prei`/`pre` | prefix to prepend: URL-prefix-table code, then literal |
| `sufi`/`suf` | suffix to append: URL-prefix-table code, then literal |

| codec | payload | transform |
| --- | --- | --- |
| `0` | `v` | **constant** — one value for every row |
| `1` | `v: []` | plain array, one value per present row |
| `2` | `p: []`, `x: []`, `t?` | **palette** (per-response interning); with `t`, an integer entry is a dictionary code |
| `3` | `z`, `d: []` | **integer delta** — `v[0] = z`, `v[i] = v[i-1] + d[i-1]` |
| `4` | `r` | **reference** — same residuals and mask as column `r` |

Codec `4` on top of affix stripping is where the bulk of the win is: the alias
pairs, and the whole `imageUrl`/`previewImageUrl`/`homepageImageUrl`/
`gridImageUrl`/`heroImageUrl`/`tileImageUrl` family, collapse onto one stored
array of `668126_levincia`-shaped stems.

**Codec choice is made by serialising every applicable candidate and keeping the
shortest.** A codec therefore can never make a column larger than the plain
array — there is no heuristic to tune and no payload shape where delta or a
palette backfires. `compact::tests::a_column_is_never_larger_than_the_plain_array`
pins that on unsorted integers, high-cardinality strings and floats.

### 3.1 The dictionary

`GET /api/dictionary` serves the append-only code tables, adapted from
CardRail's `backend/src/codes.rs`: `games`, `languages`, `conditions`,
`printings`, `nationalities`, `artLayouts`, `rarityKinds`, `itemKinds`,
`productTypes`, `rarities`, plus the listing bit flags and the URL prefixes.

- A code is `index + 1`; `0` is never a code.
- Entries are **only appended**, never renumbered, reordered or removed, because
  a payload a client decoded with an older snapshot must keep decoding to the
  same strings forever. Retiring a value means leaving it in place.
- `VERSION` is bumped when a table gains entries, and every `c1` payload
  declares the version it was encoded against.
- Unknown values are **not** an error. `rarity` in particular is free text in
  the catalog (set-specific stamps, WCD years, bare collector numbers — 57
  distinct values across 11 fixtures), so the `rarities` table is deliberately
  partial and anything missing stays a literal string in the palette. A
  dictionary-coded palette entry is an integer; a literal is a string; the
  encoder only codes a palette whose entries are all strings, so the two can
  never be confused.

Caching has two modes, because "append-only" and "immutable" are different
promises:

- `GET /api/dictionary` — the current tables. Can gain entries, so it is
  revalidated: `max-age=3600, s-maxage=86400, stale-while-revalidate=604800`
  plus `ETag: "c1-dict-<version>"` and `304` on `If-None-Match`.
- `GET /api/dictionary?v=<version>` — a pinned version, which can never change
  its bytes, so `max-age=31536000, immutable`. A client that pins the version a
  payload declared makes one request, ever. A `?v=` that is not the current
  version is a `409` rather than a wrong body.

The dictionary's *size* contribution to a response is small and §4 does not
pretend otherwise: a 244-row set page has ~20 distinct rarities, so coding them
saves a few hundred bytes out of 324 KB. Its real value is being a stable,
immutably cacheable contract — the same codes mean the same thing in every
response, in the SPA, and in the Flutter app.

`market/src/compact.js` bundles a snapshot of the tables so a page can decode
without a second request. Drift is impossible to ship silently:
`compact::dict::tests::the_committed_snapshot_matches_the_tables` asserts
`market/src/compact-dictionary.json` equals the Rust tables, and
`market/src/compact.test.js` asserts the inline `C1_DICTIONARY` equals that
file. Regenerate with:

```sh
cd pokoin-rust
cargo run --quiet --example c1_dictionary > ../market/src/compact-dictionary.json
```

### 3.2 Negotiation and HTTP semantics

- **Opt in with `?format=c1` / `?format=c1v2`.** Cloudflare and the edge
  micro-cache key on the URL and ignore `Vary: Accept`, so only the query
  parameter keeps the two representations in separate cache entries. Through
  api.pokoin.com, `Accept: application/vnd.pokoin.c1+json` on a URL without
  `?format=` is answered as **plain JSON**: the public edge
  (`apps/api/src/http_cache.rs`, `c1_only_in_accept`) replaces that `Accept`
  before routing. In-process callers still negotiate on `Accept`. `*/*` is
  never a match — every browser sends it.
  Why (2026-10-18, read-only curl on a fresh `&zz=<random>` key): until then the
  edge rewrote an `Accept`-only ask to `?format=c1` *internally*, so Cloudflare
  stored the c1 body under the bare URL (`cf-cache-status: MISS`,
  `x-pokoin-format: c1`) and the next plain-JSON request got that c1 body as a
  `HIT` for `s-maxage=60` + `stale-while-revalidate=120`, despite `Vary: Accept`.
  The SPA decodes either form, but the Flutter apps and the extension read
  plain JSON, and anyone could do it to any public catalogue URL with one curl.
- Content type `application/json; charset=utf-8` plus `x-pokoin-format: c1`
  (since 2026-10-10; before, `application/vnd.pokoin.c1+json`). Cloudflare only
  brotli-compresses content types it knows, and an uncompressed `c1` body was
  larger on the wire than brotli'd JSON. The payload marks itself (`{"c1":1,…}`),
  so a client branches on `isC1(payload)`.
- Same status code and same `Cache-Control` as the default response.
- **`Vary: Accept` on both representations**, for caches that honour it.
  Cloudflare does not (it varies only on `Accept-Encoding`, and on `Accept` for
  images), which is why the edge never answers c1 to an `Accept`-only ask.
- `apps/api`'s Redis read cache keys `/api/marketplace-search-page` per
  representation (`:c1` suffix), for the same reason.
- `sanitize_public_json` runs before encoding, so an infrastructure error is the
  same public 503 in both representations.
- **Error and 405 bodies stay `application/json`.** They are tiny, there is
  nothing to columnarise, and the encoder envelope would make them bigger. A
  client should branch on `isC1(payload)` (or the content type) rather than
  assume.
- A payload with no columnarisable array pays a flat 31-byte envelope. That is
  why `card-versions-pikachu` (a 56-byte `{"error":…}`) is 87 bytes as `c1`.

### 3.3 Wired routes

| route | crate |
| --- | --- |
| `GET /api/dictionary` | `catalog-api` `reads::dictionary` (new) |
| `GET /api/marketplace-expansion-page` | `catalog-api` `pages::expansion_page` |
| `GET /api/marketplace-card-versions` | `catalog-api` `reads::card_versions` |
| `GET /api/marketplace-expansions` | `catalog-api` `reads::expansions` |
| `GET /api/marketplace-artist-cards` | `catalog-api` `reads::artist_cards` |
| `GET /api/marketplace-home-page` | `catalog-api` `pages::home_page` |
| `GET /api/marketplace-home` | `catalog-api` `reads::home` |
| `GET /api/marketplace-rails` | `catalog-api` `pages::rails` |
| `GET /api/marketplace-search-page` | `apps/api` `search_page` |
| `GET /api/marketplace-home/{new-cards,best-sellers,spotlight}` | `apps/api` `rails` |
| `GET /api/marketplace-list?kind=set\|artist\|name` | `apps/api` `lists` (stored `c1`) |
| `GET /api/marketplace-version-set` | `catalog-api` `pages::version_set` |
| `GET /api/marketplace-related` | `apps/api` `related` (stored `c1`) |
| `GET /api/deck-cards` | `catalog-api` `reads::deck_cards` (always `c1v2`, stored as brotli, [DECKS.md](../DECKS.md)) |

Not wired: `GET /api/marketplace-card-page` (its Redis read cache checks the
card identity in the JSON body; the related tiles inside it are available as
`c1` from `/api/marketplace-related`).

Prebuilt bodies (`marketplace_page_snapshots`, see
[RUST_RUNTIME.md](../RUST_RUNTIME.md#prebuilt-pages)) answer `c1` by encoding
the assembled JSON, or send the stored `c1` bytes when the builder kept them
(`related`).

### 3.4 What is not done

- **Serialisation.** The encoder builds a `serde_json::Value` for the compact
  document and streams it with `serde_json::to_writer` (`encode_to_vec`), so the
  document is never materialised as an intermediate `String`. It is not a
  hand-rolled streaming encoder: the handlers already hold their response as a
  `Value`, so streaming the *input* would be a much larger change to every
  handler for no size benefit. §4 reports the added cost.
- **Nested tables inside a row.** A column holding objects (`card_palette`) is
  interned by the palette codec but not itself columnarised. The palette already
  collapses it; recursing would add format surface for little gain.
- **`market/` is not wired up.** `decodeC1` is exported and tested, and no page
  calls it. Wiring belongs to whoever owns `market/` performance.

---

### 3.5 Format 2: template columns (`c1v2`)

> Added 2026-10-10 after the compression benchmark
> (`bench/c1-compression/` on branch `bench/c1-compression`).

The benchmark showed where C1 still leaves bytes on the table: URL and slug
columns are a deterministic function of other columns of the same row, but C1
stores their residuals literally, and every LZ match back to the `name` column
still costs brotli bytes per row. `canonicalPath`, for example, is
`"/marketplace/en/cards/" + {id} + "/card-" + slug{name} + "-" + slug{card_number} + "-" + slug{set}`.

Codec `5` stores such a column as a recipe (`compact/template.rs`):

```text
{ "c": 5, "s": [[col, form], …], "h": [[slot, …], …], "x": [shape, …], "l": [[<column>, …], …], "m"? }
```

- `s` — slots: another column of the row, form `0` its text (a string or a safe
  integer in decimal), form `1` its ASCII slug (lowercase ASCII alphanumerics;
  every other run between two of them becomes one `-`).
- `h` — shapes: the slots a value is made of, in order; `x` picks a shape per
  present row (omitted when there is one shape).
- `l` — per shape, the literal before each slot and after the last one, each an
  ordinary codec-0–3 column over that shape's rows.

A slot is never a template, nor a reference to one, so a decoder resolves plain
columns, then templates, then references to templates (`canonical_path` refs
the `canonicalPath` template). The encoder keeps a template only when it
serialises smaller than that column's own codec-0–4 encoding, refs included.

A document that uses codec `5` declares `"c1": 2`; one that does not stays
`"c1": 1`. Format 2 is opt-in on top of `c1`: `?format=c1v2`, or `v=2` on the
`c1` media type in `Accept`. Clients that ask for `c1` keep getting format 1, so
a cached bundle never meets a codec it cannot read. The Redis read cache keys
`:c1v2` separately.

List snapshots (`/api/marketplace-list`) also store brotli-11 copies of every
representation and serve them with `Content-Encoding: br` when the client
accepts it (`Vary: Accept, Accept-Encoding`). Cloudflare passes origin brotli
through; its own on-the-fly level is far lower (the 5ban artist snapshot: 288,557
B from Cloudflare vs 221,562 B at quality 11, −23%).

Measured on the 4,505-payload test split of the benchmark (real list snapshots of
22 TCGs plus live search and card responses), all round-trip verified byte for
byte in Rust, and 639 of them through `market/src/compact.js` in Node:

| | wire | vs `c1+br11` |
| --- | ---: | ---: |
| `c1` + brotli 11 | 13.10 MB | — |
| `c1v2` + brotli 11 | 10.76 MB | −17.9% |
| `c1v2` + brotli 5 | 12.34 MB | −5.8% |
| `c1v2` raw | 42.62 MB | (raw `c1` 58.85 MB, −27.6%) |

Encode p50 rises from 0.33 ms to 1.2 ms per payload (template planning), decode
p50 from 0.37 ms to 0.44 ms; snapshots pay the encode once per build.

Not in format 2 yet (measured, follow-up): numeric split, front coding and a
trained value dictionary (about 7 more points).

#### Shared brotli dictionary (`dcb`, RFC 9842)

`c1v2` list snapshots also ship a `dcb` copy: brotli 11 against a 128 KB raw
dictionary trained on every list snapshot
(`pokoin-rust/apps/api/assets/c1-shared-<id>.dict`, id = first 8 bytes of its
SHA-256). The `pokoin-shared-dictionary` crate wraps Google's C brotli (vendored
by `brotlic-sys`) because the pure-Rust crate has no raw shared dictionary.

The current id is `d30efab9dda40a4b`. Its `Available-Dictionary` value is
`:0w76ud2kCkt2+0xtRnsSk9UcC4eXv5KPeFtQvaJapOQ=:`.
`the_bypass_rule_and_spa_id_match_the_shipped_dictionary` recomputes both from
the file and fails if this section or `LIST_DICTIONARY_ID` drifts.

- `GET /api/c1-dictionary` serves the dictionary with
  `Use-As-Dictionary: match="/api/marketplace-list?*", id="<id>"` (CORS, one day,
  ETag = id). The SPA adds `<link rel="compression-dictionary">` once, after its
  first list snapshot, only where the browser supports it (Chromium 130+).
- **Plain URL** (`/api/marketplace-list?kind=set|artist|name&key=&format=c1v2`,
  no `dict`) never answers `Content-Encoding: dcb`, whatever headers arrive.
  It stays `br` or identity with `LIST_CACHE`
  (`public, max-age=120, s-maxage=900, stale-while-revalidate=86400`).
  `kind=seller` is unchanged and has no `dcb` copy.
- **`dict=<id>` URL.** Origin emits `dcb` only when `dict` equals the current
  id, `Accept-Encoding` contains `dcb` (not `q=0`), `Available-Dictionary`
  matches, and the row's `dcb_dict` is that id. That response uses `LIST_CACHE`.
  Any other `dict=` value (missing header, wrong hash, stale row, unknown id)
  is the `br` or identity bytes with
  `Cache-Control: public, max-age=120, s-maxage=0`.
  `s-maxage=0` is not stored by the Rust edge. `private` is not used: a private
  200 marks the whole `/api/marketplace-list` pathname uncacheable for five
  minutes. `Vary: Accept, Accept-Encoding, Available-Dictionary`.
  `x-pokoin-dictionary` (CORS-exposed) names the current id on every c1v2 list.
- Snapshots record `dcb_c1v2` and `dcb_dict`; a row built with an older
  dictionary is rebuilt by the next list job and falls back to `br` meanwhile.
- **Live in Chromium since 2026-10-18.** `LIST_DICTIONARY_ENABLED` is `true`,
  the zone Bypass rule is the last rule of the `http_request_cache_settings`
  ruleset, and `shared_dictionary_mode` is `passthrough`. The curl matrix passed
  that day: `dcb` only with `dict=` plus the matching dictionary, and a stored
  `dcb` object was never replayed to `br`, gzip or identity clients (they got
  `s-maxage=0`, `DYNAMIC`). Zone `pokoin.com` is on the Free plan. The plain
  list URL answered `cf-cache-status: DYNAMIC` under both `disabled` and
  `passthrough` that day, so it is served by the Rust edge micro-cache rather
  than Cloudflare's cache; that predates this rollout. Before 2026-10-18 the
  mode was `disabled` (Cloudflare then strips `dcb` from `Accept-Encoding`). On 2026-10-10 `passthrough` cached one `dcb` body and
  replayed it to `br`, gzip and identity clients, because the zone cache key
  is the URL and does not include `Available-Dictionary`. There is no custom
  cache key on the Free plan. The `dict=` query is the second cache key.

On the benchmark's 469-payload test subset `dcb` on top of `c1v2` is a further
−18.3% (−36.6% vs `c1` + brotli 11). A warm Chromium HIT is that much smaller
at the same edge RTT. Firefox, Safari, the Flutter app and the extension keep
the plain URL.

##### Cloudflare Bypass rule (Free plan)

Action: **Bypass cache**. A request with no `dict` argument does not match.
Generated from the shipped dictionary (do not edit the hash by hand):

```
(http.request.uri.path eq "/api/marketplace-list" and http.request.uri.args["dict"][0] ne "" and not (http.request.uri.args["dict"][0] eq "d30efab9dda40a4b" and http.request.headers["available-dictionary"][0] eq ":0w76ud2kCkt2+0xtRnsSk9UcC4eXv5KPeFtQvaJapOQ=:" and lower(http.request.headers["accept-encoding"][0]) contains "dcb"))
```

Fields used (`http.request.uri.path`, `http.request.uri.args`, `http.request.headers`, `lower`, `eq` / `ne` / `contains`) are on every plan. Confirm the zone is still Free (`GET /zones/:id` → `plan.name`) and that this expression saves. If it is rejected, do not turn on `passthrough`.

##### Rollout

Do these in order. Stop if a step fails.

1. Deploy the origin to the Pi and to the nezopt k3s overflow (same commit). Both must refuse `dcb` on the plain URL before the zone changes.
2. Add the Bypass rule above on `api.pokoin.com`.
3. Set the zone setting `shared_dictionary_mode` to `passthrough`.
4. Run the curl matrix below. Purge that one list URL first.
5. Only then set `LIST_DICTIONARY_ENABLED` to `true` and deploy the web app.

##### Curl matrix

`curl` does not send `Accept-Encoding` unless you do. Against
`https://api.pokoin.com/api/marketplace-list?kind=set&key=<a-real-set>&format=c1v2`:

| Request | Expect |
| --- | --- |
| `Accept-Encoding: br` | `content-encoding: br`, second call `cf-cache-status: HIT` |
| `Accept-Encoding: br, dcb` and `Available-Dictionary: :0w76ud2kCkt2+0xtRnsSk9UcC4eXv5KPeFtQvaJapOQ=:` and no `dict` | `br`, never `dcb` |
| same headers plus `&dict=d30efab9dda40a4b` | `content-encoding: dcb`, `cache-control` contains `s-maxage=900`, second call HIT; body starts `ff 44 43 42` then the 32-byte SHA-256 |
| `&dict=d30efab9dda40a4b` with `Accept-Encoding: br` only, then the same URL with the matching dictionary headers | the second call is `dcb` (MISS, then HIT), not the first call's `br` |
| `&dict=d30efab9dda40a4b` with a different `Available-Dictionary`, after the `dcb` HIT | not `dcb` (`cf-cache-status` BYPASS or DYNAMIC), `br`, `s-maxage=0` |
| `&dict=not-the-id` with the matching dictionary headers | `br` or identity, `s-maxage=0` |

##### Rotation

A new dictionary is a new file `c1-shared-<id>.dict`. The same change updates the Bypass literal and `LIST_DICTIONARY_ID` (the Rust test fails if either still names the old id). Ship both origins before the new rule is the one Cloudflare evaluates. Until the rule's hash matches, `dict=` requests bypass and origin still answers `dcb` only when the header matches the binary's dictionary. An old `dict=<previous id>` is not the current id, so it is `br` with `s-maxage=0` and cannot pin a `dcb` body. Rows whose `dcb_dict` is stale stay on `br` until the list job rebuilds them.

##### Rollback

1. Set `LIST_DICTIONARY_ENABLED` back to `false` and deploy the web app. New pages stop sending `dict=`.
2. Set `shared_dictionary_mode` back to `disabled`.
3. Purge `api.pokoin.com/api/marketplace-list`. A disabled zone still replays a stored `dcb` object until that purge.
4. Delete the Bypass rule.

No origin rollback is required for the kill switch: without `dict=`, the plain URL cannot be `dcb`.

##### Other clients (Flutter, MV3 extension)

The Flutter app and the extension send `br` only and must keep requesting the plain URL. The MV3 extension's dormant Rust/WASM `dcb` decoder, if it is switched on, uses the same contract as the SPA:

- Dictionary: `GET /api/c1-dictionary`. Hold the raw bytes, the `Use-As-Dictionary` id, and the SHA-256.
- List: `GET /api/marketplace-list?kind=set|artist|name&key=<key>&format=c1v2&dict=<id>` with `Accept-Encoding: br, dcb` and `Available-Dictionary: :<base64 sha256>:`. Do not add `dict` on `kind=seller`.
- Decode a `Content-Encoding: dcb` body only when `x-pokoin-dictionary` equals the id you hold. The body is RFC 9842: magic `ff 44 43 42`, then the 32-byte SHA-256, then the brotli stream. Those 32 bytes must equal your dictionary's hash. If the header, the magic, or the hash disagrees, or the fetch fails, drop the bytes and GET the plain URL with `Accept-Encoding: br`.
- A `dict=` response that is `br` or identity (`s-maxage=0`) is already decodable. Do not run it through the dictionary decoder.

## 4. Measurements

### 4.1 Two corpora — which table is which

There are two sets of numbers below, and conflating them would overstate the
result:

| | rows per fixture | size | in the repo? |
| --- | --- | --- | --- |
| **Full captures** (§4.2) | all (up to 400) | 2.0 MB | **no** |
| **Committed corpus** (§4.3) | first 16 | 196 KB | yes |

§4.2 is the production claim: whole responses, exactly as `api.pokoin.com`
served them. Those captures are **not committed** — 2.0 MB of JSON on `main`
was not worth it — so that table is not reproducible from a clone alone.

§4.3 is what a clone *does* reproduce. It is lower, and necessarily so:
per-table overhead amortises over row count, so a 16-row table pays the same
column header for a sixteenth of the rows. Quote §4.2 for "how big is the
win", and §4.3 when checking that a change did not regress.

Reproduce §4.3 with:

```sh
pip install brotli zstandard
python3 docs/handoff/compact-c1/measure-sizes.py
```

That runs `pokoin-rust/crates/api-common/examples/c1_measure.rs` over
`docs/handoff/compact-c1/fixtures/` — which also asserts the byte-for-byte
round trip for each — then compresses both bodies, and prints the corpus it
used in its header. For §4.2, re-capture the full responses (read-only public
GETs for the routes named in each filename) and run `c1_measure` on those
directly.

Timings are the best of 7 passes on the cloud session's container, so treat
them as orders of magnitude, not benchmarks. `serialize` is what the handler
already spends turning its `Value` into the default body, so
`encode − serialize` is what `c1` adds. `decode` is the **Rust** decoder,
included because it is the round-trip check; the browser decoder is
`market/src/compact.js` and has not been profiled in a browser yet.

### 4.2 Full captures (production sizes, not committed)

brotli q11, zstd level 19.

| fixture | rows | default | c1 | c1 vs default | default+br | c1+br | c1+br vs default+br | serialize | encode | decode |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `artist-arita` | 400 | 822.2 KB | 164.4 KB | −80.0% | 33.0 KB | 25.6 KB | −22.4% | 0.97 ms | 9.19 ms | 8.21 ms |
| `card-versions-card` | 0 | 1.5 KB | 1.5 KB | +2.0% | 614 B | 614 B | ±0% | 0.00 ms | 0.01 ms | 0.01 ms |
| `card-versions-expansion` | 268 | 397.7 KB | 83.4 KB | −79.0% | 19.1 KB | 13.2 KB | −31.2% | 0.46 ms | 4.19 ms | 2.87 ms |
| `card-versions-pikachu` | 0 | 56 B | 87 B | +55.4% | 56 B | 69 B | +23.2% | 0.00 ms | 0.00 ms | 0.00 ms |
| `expansion-base-set` | 102 | 135.1 KB | 14.5 KB | −89.3% | 6.8 KB | 3.6 KB | −47.6% | 0.10 ms | 0.93 ms | 1.08 ms |
| `expansion-destined-rivals` | 244 | 316.8 KB | 33.4 KB | −89.5% | 17.2 KB | 8.3 KB | −51.8% | 0.28 ms | 2.34 ms | 2.36 ms |
| `home-page` | 201 | 111.4 KB | 13.6 KB | −87.8% | 7.1 KB | 4.2 KB | −40.8% | 0.09 ms | 1.00 ms | 0.94 ms |
| `rails-best-sellers` | 24 | 14.0 KB | 3.3 KB | −76.5% | 1.6 KB | 1.3 KB | −22.0% | 0.01 ms | 0.14 ms | 0.12 ms |
| `rails-new-cards` | 40 | 22.5 KB | 3.6 KB | −84.0% | 1.6 KB | 1.2 KB | −27.8% | 0.02 ms | 0.20 ms | 0.21 ms |
| `rails-spotlight` | 60 | 32.6 KB | 4.2 KB | −87.0% | 2.3 KB | 1.5 KB | −35.4% | 0.03 ms | 0.31 ms | 0.31 ms |
| `search-charizard` | 106 | 145.7 KB | 39.7 KB | −72.8% | 9.4 KB | 6.5 KB | −30.1% | 0.12 ms | 1.33 ms | 1.06 ms |
| **all 11** | | 1.95 MB | 361.7 KB | **−81.9%** | 98.8 KB | 66.0 KB | **−33.2%** | | | |

### Other encodings, same bodies

| encoding | all 11 fixtures | vs default raw | vs default+brotli |
| --- | --- | --- | --- |
| default JSON | 1.95 MB | ±0% | +1923.4% |
| default JSON + brotli q11 | 98.8 KB | −95.1% | ±0% |
| default JSON + zstd 19 | 108.9 KB | −94.6% | +10.2% |
| default JSON + zstd 19 + shared dictionary (110.0 KB) | 94.6 KB | −95.3% | −4.3% |
| c1 | 361.7 KB | −81.9% | +266.0% |
| c1 + brotli q11 | 66.0 KB | −96.7% | −33.2% |
| c1 + zstd 19 | 74.3 KB | −96.3% | −24.8% |

### 4.3 Committed corpus (16 rows per fixture — what a clone reproduces)

11 fixtures, 310 encoded rows across 18 tables, 196.3 KB of JSON. (More rows
than 11 × 16 because the `sections` id arrays stay whole as vector tables.)
brotli q11, zstd level 19.

| encoding | all 11 fixtures | vs default |
| --- | --- | --- |
| default JSON | 196.3 KB | ±0% |
| c1 | 43.3 KB | **−78.0%** |
| default JSON + brotli q11 | 16.9 KB | — |
| c1 + brotli q11 | 13.6 KB | **−19.5%** |
| default JSON + zstd 19 | 19.1 KB | — |
| c1 + zstd 19 | 15.5 KB | −18.7% |

Against §4.2's −81.9% raw / −33.2% brotli'd. The raw figure holds up well; the
brotli figure is the one that shrinks, because fewer rows leave less repetition
for `c1` to strip before the compressor sees it. Truncating further makes this
worse fast — 8 rows measures −69.0% raw — which is why the corpus is 16 rows
and not fewer (see §5 for the coverage reason).

Main's encoder emits **format 1** for every fixture in this corpus: none of
them trigger template columns (§3.5), so the committed vectors are format 1.

### Reading the numbers honestly

- **Raw −81.9%** is the headline, and it is the wrong number to plan with: the
  CDN compresses. It matters for anything that stores or forwards the body
  uncompressed, and for the `JSON.parse` + object-materialisation cost in the
  browser, which compression does not help at all.
- **After brotli, −33.2%** is the number that lands on real users. On the set
  page specifically it is −51.8% (17.2 KB → 8.3 KB).
- **`search-charizard` benefits least** (−30.1% brotli'd) because its rows are
  genuinely heterogeneous: 100 different cards from different sets, with
  `card_palette` objects and few constant columns.
- **Tiny payloads get slightly bigger.** The envelope is 31 bytes. An error body
  is 56 B → 87 B. Irrelevant in absolute terms, and §3.2 explains why error
  bodies stay plain JSON anyway.
- **Encode cost is real but small**, and roughly 8–10× the serialise it replaces
  (2.3 ms vs 0.28 ms on the 244-row set page; 9.2 ms vs 0.97 ms on the 400-row
  artist page). That is CPU at the origin traded for bytes on the wire and
  objects in the browser. It is also the cost of the serialise-every-candidate
  codec choice, which is deliberate: it is what guarantees no column ever gets
  bigger. If this ever matters, the obvious optimisation is to skip the
  candidate measurement for columns above some width.
- The 400-row artist page is the one case where encode time is worth watching;
  it is also the one route where the raw saving is 658 KB.

### 4.4 In the browser: wire bytes and decode time (2026-10-18)

Live api.pokoin.com bodies for the routes the SPA reads, each fetched as JSON,
`?format=c1` and `?format=c1v2`. **Wire** is what Cloudflare sends a browser
with `Accept-Encoding: br` (`curl -w %{size_download}`). **Decode** is the whole
main-thread step after the network, the same as `decodeApiText`: UTF-8 bytes →
string → `JSON.parse` → `decodeC1` when the body is c1. Median of 40 interleaved
runs on Chrome 152 (headless, Ryzen 5 7600), at 1× and with CDP
`Emulation.setCPUThrottlingRate(4)` (Lighthouse's mobile profile); the browser
pane on an Apple-silicon Mac agrees in shape (artist page 4.8 → 3.5 ms).

| payload | JSON wire | c1 wire | c1v2 wire | JSON decode 1× / 4× | c1 decode 1× / 4× | c1v2 decode 1× / 4× |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| search `charizard` (90 KB raw) | 8.2 KB | 5.5 KB | 4.7 KB | 0.3 / 0.6 ms | 0.3 / 0.9 ms | 0.4 / 1.1 ms |
| set desk `base-set` (140 KB) | 9.9 KB | 4.7 KB | 4.2 KB | 0.5 / 1.1 ms | 0.2 / 1.1 ms | 0.4 / 2.0 ms |
| set desk `destined-rivals` (328 KB) | 24.8 KB | 11.0 KB | 8.6 KB | 1.2 / 2.9 ms | 0.6 / 2.2 ms | 1.0 / 4.4 ms |
| expansion index (144 KB) | 15.3 KB | 11.7 KB | 9.9 KB | 0.6 / 1.2 ms | 0.3 / 1.1 ms | 0.6 / 2.7 ms |
| artist `mitsuhiro-arita` (3.8 MB) | 206 KB | 135 KB | 110 KB | 15.7 / **59.9 ms** | 8.5 / **32.2 ms** | 10.1 / 38.1 ms |
| list snapshot, artist arita (2.2 MB) | 118 KB | 93 KB | 65 KB | 8.1 / 35.1 ms | 4.2 / 20.7 ms | 6.8 / 30.8 ms |
| suggest `mew` (12 KB) | 1.92 KB | 1.99 KB | (= c1) | < 0.1 ms | < 0.1 ms | |
| card-versions (1.8 KB) | 672 B | 696 B | (= c1) | < 0.1 ms | < 0.1 ms | |

- **Decode is never the cost.** Below ~300 KB raw every variant is within
  ±1 ms of `JSON.parse`, even at 4×. On the big pages c1 *halves* the
  main-thread block: the artist page drops from a 60 ms long task to 32 ms at
  4×, because the decoder materialises interned rows instead of parsing 3.8 MB
  of repeated keys. §2.3's premise holds.
- **c1v2 trades decode for bytes.** Template expansion makes it slower than c1
  (artist 38 vs 32 ms at 4×) but still faster than JSON, and 15–30% smaller on
  the wire than c1. Lists, which are c1v2 + origin brotli 11, are the right
  place for it.
- **Two routes do not benefit:** `suggest` and `card-versions` are 3–4% *larger*
  as c1 (+25–70 B), with no decode difference. Harmless, but nothing gained.
- **`dcb` does not overtake c1; it stacks on it.** Brotli 11 with the shared
  `c1-shared-d30efab9dda40a4b.dict` (computed locally; the zone path is off,
  §3.5): list `base-set` c1v2 3.4 → 2.5 KB, list arita 64.9 → 61.2 KB; plain
  JSON with the same dictionary only goes 7.4 → 6.8 KB and 117.8 → 114.9 KB,
  because the dictionary was trained on c1v2.
- Row order of a search can differ between two requests (ties), so the
  `charizard`/`pikachu` c1 body was not byte-equal to the JSON fetched a moment
  later; decode correctness is pinned by the fixture round trips (§5), not by
  this table.

---

## 5. Tests

| test | what it pins |
| --- | --- |
| `compact::tests::*` (api-common) | round trip on synthetic set/search/home shapes, absent keys, mixed-type columns, unicode, floats, nulls, 2^53 bounds, bodies that already use the `$c1` marker, `Vary`/content type/cache in both representations, sanitised errors, and "no column is bigger than the plain array" |
| `compact::encode::tests::*` | subsequence check, canonical-integer guard, UTF-8-safe affixes, URL-prefix splitting, ref formation |
| `compact::decode::tests::*` | rejects foreign documents, forward references, length mismatches, unknown dictionary codes |
| `compact::dict::tests::*` | codes are 1-based and round trip, no duplicates, every ingest game present, flag bits are distinct powers of two, **the committed JS snapshot matches the Rust tables** |
| `pages::tests::live_response_fixtures_round_trip_through_c1` | the six captured live responses the parity tests use |
| `pages::tests::handler_bodies_round_trip_through_c1` | bodies the page BFFs actually build, from production rows |
| `pages::tests::target_routes_negotiate_the_compact_representation` | a route answers `c1` only when asked, with `Vary: Accept` either way, and never for a browser's `*/*` |
| `reads::dictionary::tests::*` | tables, `ETag`, `304`, pinned-immutable, `409` on an unknown version, `405` |
| `market/src/compact.test.js` | **cross-language**: the browser decoder rebuilds all 11 real payloads, encoded by the real Rust encoder, byte for byte; plus codecs, masks, vectors, marker escaping, every error path, and a stale-dictionary diagnostic |

The JS test decodes committed Rust output in `docs/handoff/compact-c1/c1/`.
Regenerate it whenever the encoder **or the fixtures** change:

```sh
cd pokoin-rust
cargo run --release --example c1_measure -- \
  ../docs/handoff/compact-c1/c1 ../docs/handoff/compact-c1/fixtures/*.json
rm -f ../docs/handoff/compact-c1/c1/*.default.json
```

### Why the corpus is 16 rows

The committed fixtures are truncated (§4.1), and row count is not just a size
knob — it decides which codecs the corpus exercises at all. Measured by
encoding each candidate corpus and reading back which codecs and modifiers
appear in the emitted columns:

| rows | corpus | codecs | presence mask (`m`) | dictionary tables |
| --- | --- | --- | --- | --- |
| 4 | 55 KB | 5/5 | no | `rarities` |
| 8 | 106 KB | 5/5 | **no** | `rarities` |
| 12 | 152 KB | 5/5 | **no** | `rarities` |
| **16** | **196 KB** | **5/5** | **yes** | `rarities` |
| 24 | 279 KB | 5/5 | yes | `rarities`, `nationalities` |
| full | 2.0 MB | 5/5 | yes | `rarities`, `nationalities`, `productTypes` |

Below 16 rows the optional pricing columns become constants and the
**presence-mask path stops being exercised on real data** — the one path whose
real-world trigger (a key present on some rows only) is hard to invent
convincingly. At 16 it fires on `lowest_price_pkn`, `listed_quantity` and
`has_cardtrader_listing` in `artist-arita`.

Dictionary-coded palettes for `nationalities` and `productTypes` need 24+ rows
and the full corpus respectively, so those stay covered synthetically by
`compact::tests::a_dictionary_coded_column_uses_codes` and
`compact::dict::tests::codes_are_one_based_and_round_trip`. Coding a
`productType` column is the same encoder branch as a `nationality` one, so the
extra 80–160 KB of fixtures was not worth it.

Re-derive the table with `truncate-fixtures.py --rows N` plus `c1_measure`, and
inspect the `c` / `m` / `t` keys of the emitted columns.

---

## 6. Rollout

Where it stands on 2026-10-18:

1. **Done.** Encoder, `/api/dictionary`, decoder, tests (#284); the SPA reads
   catalogue routes with `?format=c1` (`C1_READS` in `market/src/api.js`, on;
   its comment has the 2026-10-12 size check) and list snapshots as `format=c1v2`.
2. **The cache-key gate.** `?format=` puts c1 in its own Cloudflare cache entry,
   so the SPA was never exposed. The `Accept`-only path was: see §3.2. The fix
   is in the origin (`http_cache::edge` answers JSON to it), so **no Cloudflare
   zone change is needed**. Ship order: deploy the API to the Pi and the k3s
   overflow (both run the edge listener), then rerun the probe below; any c1
   body already cached under a bare URL ages out within 3 minutes
   (`s-maxage=60` + `stale-while-revalidate=120`), so no purge either.

   ```sh
   U="https://api.pokoin.com/api/marketplace-search-page?q=charizard&limit=24&zz=$RANDOM$RANDOM"
   curl -s -o /dev/null -D - -H 'Accept: application/vnd.pokoin.c1+json' "$U" | grep -i x-pokoin-format  # expect nothing
   curl -s "$U" | head -c 12                                                                           # expect {"query":
   ```
3. **Measured in a browser** (§4.4): decode is not a cost anywhere and halves
   the long task on the big pages.
4. **Optional trims** (not done): drop `format=c1` for `suggest` and
   `card-versions`, which gain nothing; consider `c1v2` for `artist-cards` and
   the set desk (−15–20% wire for ~+20% decode).
5. **Flutter / extension.** Plain JSON today. If they ever opt in, they use
   `?format=`, never `Accept`.

### Backing out

Client-side: set `C1_READS = false` and the SPA reads plain JSON again. Nothing
is removed from the default representation, so a rollback never needs a server
deploy. The edge's JSON answer to an `Accept`-only ask is independent of it and
should stay.

### When this needs revisiting

- If Safari and Firefox ship Compression Dictionary Transport, re-measure §2.6:
  `c1 + dcz` with a dictionary trained on `c1` documents could beat both.
- If the catalogue contract is ever renegotiated and the 13 duplicate columns go
  away, most of `c1`'s advantage goes with them (§2.7). Re-measure before
  keeping it.
