# HD card images (leftover upgrades)

On 2026-10-19, 10,470 Pokémon leftover scans on the CDN (10,626 JPEG keys plus
their `_homepage.webp`) were replaced by a larger scan of the **same printing**:

| Source | Cards | Typical size |
| --- | --- | --- |
| artofpkm (pokemon-card.com official JP images) | 9,159 Japanese | 255×361 / 500×698 → 868×1212 |
| tcgdex `en` | 1,255 western | 400×550 / 255×361 → 600×825 (591×825 at 63:88) |
| tcgdex `ja` | 56 Japanese | → 600×825 |

The bytes replaced the existing keys (the CDN resolves a card to its shortest
slug-compatible JPEG, so a new key would not be served). The browser and
Cloudflare caches are bypassed by cache token `hd1` in
`market/src/data/catalog-image-cache.json` (304 ranges, shared with the Rust
`deskArtUrl`). A range never spans an id that already has another token unless
that id itself was upgraded; a non-upgraded id inside a range only refetches its
unchanged bytes.

## Tool

`tools/hd-scan-upgrade` (Rust, own workspace; review sheets with `sheets.sh`):

```bash
cd tools/hd-scan-upgrade && CARGO_TARGET_DIR=~/tmp/hd-card-images/target cargo build --release
B=~/tmp/hd-card-images/target/release/hd-scan-upgrade
$B ap-index --catalog <artofpkm>/catalog.jsonl --out ap-printings.tsv --sets ap-sets.tsv
$B match --catalog catalog.tsv --objects ~/data/pokoin-leftovers/objects --data market/src/data \
  --tcgdex-root ~/mnt/mybook/datasets/tcg/pokoin-cdn --ap-printings ap-printings.tsv \
  --ap-sets ap-sets.tsv --ap-root <artofpkm> --out run
$B remeasure --objects ~/data/pokoin-leftovers/objects --pairs run/pairs.tsv --out run/pairs-ed.tsv
$B decide --pairs run/pairs-ed.tsv --out run/final.tsv
$B encode --pairs run/final.tsv --ids accepted.ids --out stage
```

`catalog.tsv` is `marketplace_search_candidates` singles joined to
`pokoin_pokemon_expansions` on `normalized_name` (ct_id, card_id, name,
card_number, expansion, expansion_id, code, nationality, official_id,
official_source, kind, art_layout, product_type, version, image_url).

## Acceptance rules

- **Join.** Western: tcgdex `en` by official set id + collector number; the
  names must agree. TCG Pocket (`tcgp`) is excluded. Japanese: tcgdex `ja` by set id
  + number, and artofpkm by expansion name + number (the English names must share
  a word).
- **Size.** The candidate is at least 1.3× taller and wider than the served JPEG.
- **Visual.** Both scans normalised to 63:88 and aligned (scale ±6 %, shift
  ±4 px at 126×176). Whole card NCC ≥ 0.98, artwork window ≥ 0.97, worst 6×8 tile
  z-diff ≤ 0.30. Colour difference ≥ 16 goes to review (holo / foil variants).
- **1st Edition.** A template match of the Japanese "1 EDITION" mark (DP and BW
  styles, `templates/`) runs on both scans. A mark on one side only rejects the pair
  (529) or holds it for review (273). Beat of the Frontier Medicham Lv.48 43/100
  is the case that showed it: the CDN had the unlimited print, artofpkm the 1st
  Edition.
- **WOTC.** tcgdex `en` pairs from the WOTC era are rejected (tcgdex mixes 1st
  Edition prints there). Listed Base Set (expansion 1472) stays the unlimited
  TCGPlayer photo (D00000W, D000013).
- **Skipped.** Ids pinned by an `ids` rule in the cache-token file, placeholder
  leftovers (`pokoin-placeholder-leftovers.json`), and LEGEND/BREAK (the sources
  store them landscape).
- **Several keys.** When a card has two slug families
  (`togetic-39-147-aquapolis` and `togetic-full-v4`), every JPEG of that ct_id
  that passes the core check on its own is replaced.
- **Sharpness** is logged but not used: the small scans' JPEG noise scored as
  "sharper" than real detail.

Encoding: the source is made exactly 63:88 at its own height (transparent tcgdex
corners are flattened onto the card's border colour). Output is JPEG q92 and
`_homepage.webp` at 240 px wide (480 px since 2026-10-20), q82, the same as `scripts/ingest-missing-product-images.py`.

## Lists

- `tools/hd-scan-upgrade/runs/hd1-upgraded.tsv`: the 10,470 cards (ct_id, card_id,
  source, source ref, old size, new height). Use these ct_ids to re-embed the
  CLIP / `cdn_milo` galleries; that has not been run (GPU mutex, see
  `pokoin-cardapp/notes/NEZOPT_GPU.md`).
- `tools/hd-scan-upgrade/runs/hd1-review.tsv`: 1,543 pairs held for review (near
  the thresholds, colour, edition-unsure, stamped). They were **not** written.

## Rollback

The replaced objects are in `backups/hd1-20261019/` beside `objects/` on every
store: nezopt NVMe `~/data/pokoin-leftovers/`, the 15T copy
`~/mnt/mybook/pokoin-pi-card-images/`, and the Pi `/srv/pokoin/card-images/`.
Copy them back (`rsync -a backups/hd1-20261019/ objects/`) and change the `hd1`
token to a new one, so caches refetch.

## Derived previews (`tools/preview-regen`)

The desk, zoom, promo fan, album crops (CSS), og:image and JSON-LD all use the
master JPEG. Every grid tile and the suggest thumb + illustration crop use the
`_homepage.webp` sibling (480 px, q82, since 2026-10-20; was 240 px). `objects/previews/{stem}.webp` (96 px) is
legacy and is not used by Pokémon tiles. `artcut/` crops are CLIP-only (nezopt).
A thumb must be its master, downscaled.

```bash
cd tools/preview-regen && CARGO_TARGET_DIR=~/tmp/hd-card-images/target cargo build --release
B=~/tmp/hd-card-images/target/release/preview-regen
$B audit --objects ~/data/pokoin-leftovers/objects --previews ~/data/pokoin-leftovers/objects/previews \
  --visual --out audit.tsv          # ~2 min for 88k masters, read-only
$B encode --objects ~/data/pokoin-leftovers/objects --keys keys.txt --out stage --width 240
```

`audit` flags `home_mismatch` when the thumb is not a picture of its master
(48×67 grey NCC < 0.90 whole or < 0.85 artwork), `home_older`, `no_home`,
`home_width`, `small_master` (< 240 px). `encode` writes to a staging directory only.
Landscape masters (55 XY BREAK `full-v4` at 1024×734) are skipped: their thumbs are
stored rotated for `.is-landscape`.

**Decoder.** `image` 0.25 (zune-jpeg 0.5.15) decodes the hd1 `jpeg-encoder` masters
as a washed-out ghost; libjpeg and browsers read them fine. Rust tools that read CDN
JPEGs must decode them with `jpeg-decoder` (as `preview-regen` does). The first
audit run with `image` reported 11,412 false mismatches.

### 480 px thumbs, token t480 (20 October 2026)

All Pokémon `_homepage.webp` were rebuilt from their masters at 480 px wide (q82,
mean ~47 KB; was 240 px, ~19 KB) because 240 px tiles were upscaled on 2× screens
(155 CSS px tiles = 310 device px). Each store got the thumb of **its own** master:
the stores had drifted (5,420 masters differ between the nezopt NVMe mirror and the
Pi; the 15T copy follows the Pi), so Pi and 15T thumbs for those keys come from the
Pi master. 931 old thumbs were another picture than their master (189 grey
CardTrader placeholders over real scans, ~430 other variants); all fixed by the
rebuild. The 55 landscape BREAK masters kept their rotated thumbs.

- Written: NVMe 88,713, 15T 85,754, Pi 88,705 thumbs, plus Wigglytuff 13/100
  (`114719`, token `wg1`: the stamped reverse-holo scan replaced by the Holo Rare from
  pokemontcg.io `ex14/13_hires.png`, 591×825) on every store.
- Old files: `backups/thumbs480-20261020/` beside `objects/` on each store.
- Cache: `thumbToken` `t480` in `catalog-image-cache.json`. `withThumbToken` /
  `withoutThumbToken` (`image-urls.js`, mirrored in `desk_art.rs`) give thumbs
  `v=<id token>.t480` and strip it again when a thumb URL becomes its JPEG, so the
  desk JPEG URL is unchanged. `index.html` landing thumbs carry the same tokens.
- New thumbs: `scripts/ingest-missing-product-images.py` and `tools/hd-scan-upgrade`
  now write 480 px.
- Rollback: copy `backups/thumbs480-20261020/` back over `objects/` on each store and
  change `thumbToken`.
- Open: the 5,420 drifted masters themselves (which store holds the right scan; some
  Pi copies of WOTC prints may be 1st Edition) — not changed here.

## artofpkm instead of tcgdex (token ap1, 20 October 2026)

tcgdex images are flat digital renders, not scans (Giuseppe, 2026-10-20). The hd1
cards that came from tcgdex (1,255 `en` + 56 `ja`) were matched again against the
artofpkm download only (`--no-tcgdex --ap-western`, keyed by the printing's set
label so `Mega Evolution · Reverse Holo` never matches the regular print):

- **Replaced, 188:** 187 Mega Evolution / Chaos Rising / Phantasmal Flames
  printings (591×825 render → 733×1024 scan; every pair checked on sheets, the 63
  under the visual thresholds differ only by real holo foil) and Mega Charizard X ex
  130/094 (`356916`, was a washed-out CardTrader photo, token `ct4`). JPEG q92 +
  480 px `_homepage.webp` on NVMe, 15T and Pi, MD5-verified. Old files:
  `backups/ap1-20261020/`. Cache token `ap1` (ids rule, first in the table).
- **No artofpkm scan, 1,124:** artofpkm has no cards for most western sets
  (Chilling Reign, Lost Origin, Vivid Voltage, EX era, Scarlet & Violet, POP;
  its pages say "No cards"), nor for the 56 Japanese ones. They keep the hd1
  tcgdex-derived master (591×825). The pre-hd1 files are 255×361–400×550, so
  falling back would show an older, smaller image.
- `tcgdex/en` and `tcgdex/ja` were deleted from both CDN origins (nothing referenced
  them: 0 catalog URLs, and the SPA only builds `tcgdex/{de,es,fr,it,pt}` from
  `marketplace_leftover_lang_scans`). Lists: nezopt `~/tmp/ap-replace/deleted-*.txt`.

```bash
$B match --catalog catalog.tsv --objects ~/data/pokoin-leftovers/objects --data market/src/data \
  --tcgdex-root /nonexistent --no-tcgdex --ap-western --only-ids tcgdex.ids --min-gain 1.0 \
  --ap-printings ap-printings.tsv --ap-sets ap-sets.tsv --ap-root <artofpkm> --out run1
```

## Pictures one card late (12 December 2026)

CSM2.1 Golden Energy, cards 002 to 053 (`419111` to `419162`): the picture stored
for card n showed card n-1. The keys, the ids, the slugs and the database were
right; only the bytes behind each key were its neighbour's. The site the scans
came from has the same off-by-one, so downloading them again would put the
pictures back one card late.

A card page builds its picture address from the page name, and ignores a stored
name that does not begin with it: moving bytes under the old keys would leave the
pages pointing where they already point. So each card also gets a **new pair of
names**, its own page name with `-ge1` on the end, and the store is pointed at it:

- new files `<to_id>_<new_stem>.jpg` and `<to_id>_<new_stem>_homepage.webp`;
- every card keeps its **present names** as well, under the same fixed picture, so
  nothing that still asks for an old address is left without a file;
- the map `tools/cdn-reassign/maps/csm2-1-golden-energy.tsv`, 52 lines
  `to_id<TAB>from_id<TAB>new_stem`. Card 054 (`419163`) is on it as a `from_id`
  only: it lends a picture, is never written, and keeps its own address.

`tools/cdn-reassign` (Rust, own workspace, standard library only) moves the files.
On each store root (`~/data/pokoin-leftovers/` on the nezopt NVMe,
`~/mnt/mybook/pokoin-pi-card-images/` on the 15T, `/srv/pokoin/card-images/` on
the Pi), with `O=<root>/objects` and `K=<root>/backups/ge1-20261212`:

```bash
cd tools/cdn-reassign && CARGO_TARGET_DIR=~/tmp/hd-card-images/target cargo build --release
B=~/tmp/hd-card-images/target/release/cdn-reassign
M=maps/csm2-1-golden-energy.tsv
$B backup --objects $O --backup $K --map $M
$B apply  --objects $O --backup $K --map $M --only=419111   # dry run: one line per file
$B apply  --objects $O --backup $K --map $M --only=419111 --write
$B apply  --objects $O --backup $K --map $M --write
```

`apply` reads every source out of the backup, never out of `objects/`: one card's
source is another card's target, so a copy would destroy it. Nothing is written
before every file has been checked: an id may carry its present pair and the new
pair of the map and nothing else, each a regular non-empty file sharing one stem;
the present name must hold either its own snapshot or the bytes the map sends it;
a new-name file must be absent or already hold exactly those bytes, and it takes
the mode of the present-name file. The backup also says which name of a card is
the present one, because after an apply `objects/` holds both. Every write goes
through a temporary file in the same directory and is read back and compared.

The store is on nezopt, so the database half runs there and nowhere else. `sql`
prints one PostgreSQL transaction to stdout and connects to nothing: read it, then
pipe it into `psql`, which runs inside the `pokoin-marketplace-postgres-15t`
container and takes the database `pokoin_marketplace`. Without `--commit` it ends
in `ROLLBACK`, so a plain pipe cannot change the store.

```bash
$B sql --backup $K --map $M              # the 52 cards, present name to new name
$B sql --backup $K --map $M |
  docker exec -i pokoin-marketplace-postgres-15t psql -U pokoin_marketplace -d pokoin_marketplace
$B sql --backup $K --map $M --commit |
  docker exec -i pokoin-marketplace-postgres-15t psql -U pokoin_marketplace -d pokoin_marketplace
```

One transaction with `ON_ERROR_STOP` and a 10 s `lock_timeout`, the cards in a
temp `ON COMMIT DROP` table, then one UPDATE per table - `marketplace_cards`,
`marketplace_card_versions`, `marketplace_search_candidates` (whose UPDATE also
sets `projected_at = now()`) and `pokoin_pokemon_blueprints` - joining on the id
and requiring every column it names to still hold the value it is about to
replace. Four whole values move per card: the JPEG address, the tile address and
the two keys; `pokoin_pokemon_blueprints.image_url` is another site and is left
alone. Right after each UPDATE `GET DIAGNOSTICS` must count exactly the chosen
cards, and a second block compares the row saved before the change with the row
after it and refuses any field outside the named ones. Only names of digits, lower
case letters, `-`, `_` and `.` reach the script.

- Order: the files first on every store, then the committed script on nezopt. **The
  Pi needs the new files before it serves pictures again**, since its addresses now
  point at them; the 15T copy follows the Pi.
- Backup: `backups/ge1-20261212/` beside `objects/` on each store, the 104 present
  files as they were before the move. It is what `undo` puts back, so a second
  `backup` after an apply refuses to overwrite it.
- Nothing in `market/` changes: no rule in `catalog-image-cache.json`, no test. The
  new address is a name, not a mark on an old one.
- Way back: `$B sql --backup $K --map $M --undo --commit` piped into the same
  `psql`, **first**, so that no address points at a file that is already gone; then
  `$B undo --objects $O --backup $K --map $M --write` on each store. `undo` puts the
  present names back from the backup and removes the two new-name files, and refuses
  to touch a new-name file that does not hold exactly what `apply` wrote.
- Open: card 054 (`419163`) has no picture of its own yet and still shows 053. Its
  stored address must not be emptied: the nightly import would fetch the same wrong
  picture again. Card 001 (`419109`) was never late.
  Done on nezopt on 12 December 2026: files first, then the database, 52 cards and
  208 files. Pictures of a set are checked after the nightly import next morning.

