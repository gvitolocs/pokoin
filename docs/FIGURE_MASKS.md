# Figure masks (Qwen boxes → SAM2 silhouettes)

The artist-album hover lifts the painted Pokémon out of the card: the SPA
scales a masked duplicate of the artwork while the original painting stays
still. One lossless WebP alpha mask per CLIP `version` lives on the Pi CDN at
`/card-images/figure-masks/{version}.webp`. The mask is a **silhouette**, never
a rectangle; Qwen boxes are only SAM prompts and never reach the UI.

## Pipeline

| Stage | Script | Output |
| --- | --- | --- |
| Ground visible figures once per CLIP artwork | `scripts/qwen-artwork-figures.py` (Qwen3-VL via Ollama `:11434` on nezopt) | `scripts/out/qwen-artwork-figures.jsonl` (resumable; rows keyed by `version`) |
| Boxes → alpha masks | `scripts/build-artwork-figure-masks.py` (transformers `Sam2Model`, `facebook/sam2.1-hiera-small`, ROCm CUDA) | `/home/nez/data/pokoin-leftovers/figure-masks/{version}.webp` |
| Quality gate | `scripts/qa-figure-masks.py` | `scripts/out/figure-masks-qa.jsonl` + `figure-masks-pass.txt` |
| Retro-clean pre-cleanup masks | `scripts/clean-figure-masks.py` (`--rects` cuts a full-art silhouette to its painting, `--clip-only` cuts without re-cleaning) | `/home/nez/data/pokoin-leftovers/figure-masks-clean/`, or the `--out` a clip names |
| Upload loop | `scripts/upload-figure-masks-loop.sh` (rsync pass-list while the builder runs) | `pi-home:/srv/pokoin/card-images/objects/figure-masks/` |

The SPA resolves the URL in `market/src/art-figure-mask.js`
(`FIGURE_MASK_REV` cache-busts, currently `sam21-1`) and consumes it in
`solid/src/components/CardArt.jsx` as the album-cut hover layer. The review
page is `solid/src/pages/ArtworkHover.jsx`.

## The artifact problem (2026-09-16)

Two visible defects on certain cards, both reported on the album hover:

1. **Silhouettes empty inside in spots** — interior holes. SAM follows the
   painted background through translucent bodies (Lampent / Chandelure glass,
   Ghost-type wisps) and through holofoil windows, so the mask has lakes of
   transparency inside the creature.
2. **Granular glitch specks** — tiny disconnected island components and ragged
   jaggies along the silhouette edge, mostly on holo / textured scans where
   the foil pattern out-contrasts the creature outline.

Measured on every 10th painted mask (933 of the 10,276 built so far):

| Statistic | Value |
| --- | --- |
| Masks with ≥1% of silhouette area as interior holes | **333 (35.7%)** |
| Masks with any speck component (<50 px) | **670 (71.8%)** |
| Hole area of mask: median / p90 / max | 0.44% / 3.87% / 58.2% |
| Speck count: median / p90 / max | 4 / 76 / 627 |

Worked examples from the report (both currently **pass** QA and are live on
the CDN):

- `v249112` Lampent 42/119 Phantom Forces — holes are 3.1% of the mask
  (translucent glass body), 7 components with 6 tiny specks.
- `v249116` Chandelure 43/119 Phantom Forces holo — holes 4.3%, **56
  components, 50 of them <50 px** (foil speckle).

## Root cause

**The transformers port never fills holes or removes islands.** Upstream
`facebookresearch/sam2` runs `fill_holes_in_mask_scores` inside the image
predictor — background connected components with area ≤ `fill_hole_area`
(default 8, set by the `++model.fill_hole_area=8` hydra override in
`build_sam.py`) get flooded foreground. `transformers.Sam2Model` — what
`build-artwork-figure-masks.py` imports — ships **no such post-processing**
(in transformers only `sam3_video` has `fill_hole_area`). Our builder takes
SAM's best-IoU candidate per box (`multimask_output=True`), unions across
boxes, and writes the WebP directly: no morphology, no component filter, no
hole fill.

**The QA gate cannot see either defect.** `qa-figure-masks.py` checks
coverage, bleed, and box fill only. A mask full of holes and specks passes as
long as the aggregate numbers sit in range — so the artifacts upload.

**Translucent / foil subjects are the trigger.** This is the documented SAM
failure mode on transparent and mirror surfaces (see references below):
background visible through the body breaks SAM's grouping, and specular foil
texture spawns false-positive fragments.

## Cleanup (applied 2026-09-16, on test only)

`build-artwork-figure-masks.py` now runs `clean_mask` on every union before
`write_mask` (opt out with `--no-clean`):

- one 3×3 binary closing to settle jaggies (padded first — scipy erodes with
  `border_value=0`, which would eat silhouettes touching the image edge),
- drop connected components under `max(32 px, 0.2% of the largest component)`
  so specks die and real second figures / cameos survive,
- fill interior background components up to 5% of the mask area, so Lampent
  glass lakes close while genuinely open silhouettes keep their gaps.

`scripts/qa-figure-masks.py` grew the matching gate checks: `holes`
(`--max-hole-ratio`, default 0.02) and `specks` (`--max-specks`, default 0).

`scripts/clean-figure-masks.py` retro-cleaned the already-built 10,276 masks
into `figure-masks-clean/` without re-running SAM (about 45 s, 8 workers).
Gate results over the same rows:

| Check | Before (raw SAM) | After (cleaned) |
| --- | --- | --- |
| fail specks | 6597 | 94 |
| fail holes | 1948 | 415 |
| fail coverage / fill (real SAM misses, untouched) | 1335 / 1103 | 1351 / 1102 |

Showcase versions after cleaning: Lampent `v249112` holes 3.1% → 0,
Chandelure `v249116` specks 50 → 0, Noivern GX `v224472` specks 579 → 0.
Gyarados GX `v226758` keeps one large open gap (over the 5% cap — art gaps
must survive) and stays a QA `holes` fail on purpose.

### Where to see before / after

- **Test board**: `/artwork` on the Solid dev server (`npm run dev` in
  `solid/`) — "Hole and speck cleanup" section
  renders each card twice, wearing the raw production mask vs the cleaned
  one, with alpha previews under each pair. `CardArt` takes a `figureMask`
  override prop for this; production cards still resolve
  `artworkFigureMaskSrc` unchanged.
- **CDN**: the cleaned set is rsynced to
  `pi-home:/srv/pokoin/card-images/objects/figure-masks-clean/`, i.e.
  `https://cdn.pokoin.com/figure-masks-clean/{version}.webp`. Production
  `figure-masks/` is untouched.

### Production flip (applied 2026-09-17)

`market/src/art-figure-mask.js` points at `figure-masks-clean/` with
`FIGURE_MASK_REV = 'clean-1'` — fresh URLs, so the one-year immutable CDN
caches never serve the old dirty bytes. The CDN path holds only the QA pass
list (fails are pruned; QA-failing versions simply have no hover layer, same
as before). Production deploys build from GitHub pushes; the flip shipped in
`c84385c`. The remaining versions still grounding through the Qwen job get
clean masks automatically: `scripts/ship-figure-masks-after-qwen.sh` waits
for the job, runs the builder (cleanup baked in) into `figure-masks-clean/`,
re-QAs, and rsyncs the new pass list.

## Same problem, discussed online

- [sam2 #452 — hydra overrides fill_hole_area for post processing](https://github.com/facebookresearch/sam2/issues/452)
  — asks why upstream defaults `fill_hole_area=8`; open, unanswered, but
  confirms the knob exists and only upstream applies it.
- [sam2 `misc.py` — `fill_holes_in_mask_scores`](https://github.com/facebookresearch/sam2/blob/main/sam2/utils/misc.py)
  — the upstream hole fill (background components ≤ max area flooded with
  score 0.1). Skipped entirely when the compiled connected-components kernel
  is missing, which is also what
  [#311](https://github.com/facebookresearch/sam2/issues/311) and
  [#661](https://github.com/facebookresearch/sam2/issues/661) report —
  relevant on non-CUDA builds like ROCm.
- [sam2 #243 — Python version of connected_components](https://github.com/facebookresearch/sam2/issues/243)
  — the kernel is CUDA-only upstream; pure-torch/numpy re-implementations are
  a common request, same gap we hit through transformers.
- [segment-anything `amg.py` — `remove_small_regions`](https://github.com/facebookresearch/segment-anything/blob/main/segment_anything/utils/amg.py)
  — the canonical SAM1 cleanup with `"holes"` and `"islands"` modes, applied
  by `SamAutomaticMaskGenerator.postprocess_small_regions`. The exact
  islands+holes cleanup our builder lacks.
- [transformers — `fill_hole_area` only in `sam3_video`](https://github.com/huggingface/transformers)
  (`src/transformers/models/sam3_video/`); the `sam2` text/web image model
  carries no hole fill, which is how artifacts reach our masks.
- [SAM Meets Glass: Mirror and Transparent Objects Cannot Be Easily Detected (arXiv 2305.00278)](https://arxiv.org/abs/2305.00278)
  — the academic confirmation of the Lampent failure: SAM carves holes on
  transparent bodies and fires on shiny regions (holofoil).
- [RobustSAM (CVPR 2024)](https://cvpr.thecvf.com/virtual/2024/poster/29230)
  — robustness fixes for SAM on degraded images; background option for if
  post-processing is not enough on foil scans.

## Clean-art silhouettes (artofpkm TCG Gallery, 2026-10-20)

Full-art cards print their attack text, HP and rule bars on top of the
painting, so SAM on the leftover scan cut bites and holes where text crossed
the Pokémon. artofpkm's catalog 668 ("TCG Gallery", the 2022 Pokémon TCG
Online Illustration Exhibition) has the same paintings without card text. For
100 full-art versions the album hover now uses a silhouette cut from that
clean painting, registered onto the same scan.

### Data

| Step | Tool | Output (nezopt, 15T) |
| --- | --- | --- |
| Dump catalog 668 | `tools/artofpkm-catalog` (Rust; 2 s between requests, resumable, robots-clean URLs, reuses the 2026-10-16 archive by SHA-256) | `/home/nez/mnt/mybook/datasets/tcg/artofpkm/catalog668-20261020/` (`artworks.jsonl`, `catalog.jsonl`, `assets/`, `html/`, `metadata/`, `progress.json`) |
| CLIP art-box vectors of the clean art | `scripts/embed-clean-artworks.py` (open_clip ViT-B-32 laion2b, same space as `artbox-clip.npz`) | `…/match/clean-clip.npy` |
| Match to versions | `tools/clean-art-match match` (Rust) | `…/match/match.jsonl`, `match-summary.json`, `review/` |

The dump holds 521 artworks and 599 full-resolution images (918×1280 card-sized
paintings, or the ~1106×696 window painting), plus each artwork's linked card
pages (set, collector number, illustrator). Only 22 requests went to the site;
the rest were copied from `full-20261016` after a hash check.

### Matching

CLIP art-box kNN (top 40 printings) and name + collector-number candidates
propose versions. Each is verified by registering the clean painting onto the
scan its mask is drawn on (the Qwen `image_key`) with the scanner's pure-Rust
ORB + RANSAC homography (`pokoin-scanner/native/artwork_matcher`). Verified =
a near-rectangular homography (upright, ≤15% keystone, no shear), at least 25
inliers inside the painting interior, and NCC ≥ 0.35 after warping (or ≥ 0.2
with ≥ 100 interior inliers on foil recolours). Interior-only evidence matters:
the portrait clean art of V/GX cards keeps the card frame, which otherwise
matches any card with that frame. A verified version with a different name
needs ≥ 60 interior inliers and NCC ≥ 0.6 (art reused under another name).

Result: 491 artworks matched (568 artwork–version pairs, 563 versions),
9 ambiguous, 21 unmatched (V-UNION pieces, cards missing from the catalogue,
tiny scans). A hand-checked sample of 81 pairs (40 random, all 35 with < 60
interior inliers, all 6 name mismatches) was 81/81 correct.

### Masks

SAM on the bare clean painting fails: the Qwen boxes span the whole picture
and SAM returns a part (one Unown, Electrode's white half). So:

1. `clean-art-match composite` paints the clean art over the scan, upscaled to
   ~1024 px tall: same framing and boxes as the scan builder, no card text.
2. `scripts/build-clean-art-figure-masks.py --select guided` runs the same SAM
   2.1 + `clean_mask`, but per box picks the candidate that best matches the
   production mask inside the box (granularity from production, edges from the
   clean painting).
3. `clean-art-match warp --ui-clip-objects …` downsamples to the scan, cuts
   solid card UI the body runs under (GX / attack bars, ability boxes: large
   regions where scan ≠ clean painting after an opening + closing; enclosed
   icons such as energy costs stay), and drops specks.
4. `scripts/qa-figure-masks.py`, and `clean-art-match compare` for IoU vs
   production plus before/after images.

Window-art cards keep their scan masks: their text never overlaps the
painting, and the new masks were no better there. Full-art versions ship when
they pass QA (or fail only `holes` and pass visual review, as in the 2026-09-17
salvage) and keep IoU ≥ 0.5 with production. That gives 100 versions: 94
replace a production mask, and 6 had no hover before (their scan masks failed
QA: Charizard VMAX, Zoroark GX, Rayquaza GX, …). Per-version decisions are in
`…/match/mask-decisions.jsonl`.

### Serving

The 100 masks live in `figure-masks-artofpkm/{version}.webp` on both CDN
origins (Pi `/srv/pokoin/card-images/objects/` and the nezopt mirror
`~/data/pokoin-leftovers/objects/`), in the same scan frame as
`figure-masks-clean/`. `market/src/figure-masks-artofpkm.js` lists the
versions; `artworkFigureMaskSrc` sends those to the new directory with rev
`artofpkm-1`. Nothing in `figure-masks-clean/` is overwritten, so removing a
version from the list reverts it. Upload the directory to both origins before
deploying the SPA change, or those 100 tiles lose their hover. The `/artwork`
board has a "Clean-art silhouettes" section; in dev,
`VITE_ARTOFPKM_MASK_BASE=/_review/figure-masks-artofpkm` (with the files in
`market/public/_review/`) shows unpublished masks.

### Known limits

- The hover duplicate is still the scan, so text printed over the body lifts
  with it. Lifting the clean painting itself would remove that.
- A mask is per CLIP version, drawn on one representative scan. Other
  printings of the version sit a median 1.2% of the card off that frame (p90
  3.8%, 46 of 1,297 over 5%, measured by registering the clean art on each
  printing). Per-printing masks would fix it.

## Keeping the whole creature (2026-12-25)

A hover cut-out that lifts a balloon without the cloud it rides on is worse than
no hover at all. Two things made that possible, and both are in the pipeline
rather than in SAM:

- **The prompt was as tight as the answer.** Qwen is asked for a *tight* box, and
  the builder prompted with that box unpadded, one box at a time. When Qwen
  grounds a creature as body + part, or clips the box a few pixels short of a wisp,
  SAM is told exactly that geometry.
- **The gate graded agreement with its own prompt.** `qa-figure-masks.py` measured
  the mask against the union box it was built from: a body-only silhouette in a
  body+cloud box scores well (small, tight, no bleed), and the cleanup then dropped
  whatever SAM had found of the part as an "island".

### Prompt geometry

Three decisions in `scripts/build-artwork-figure-masks.py`, and **all three are off until
asked for**: `--whole-creature` turns them on together, and each keeps its own option so a
calibration run can move one of them.

| Option | Without the flag | With `--whole-creature` | Rule |
| --- | --- | --- | --- |
| `--box-pad` | `0` (unpadded) | `0.02` | Grow each box outward by 2% of its own span, and never by less than 1.2% of the image, clamped to the picture. That floor is capped at 15% of the box's own span, or a 30-px cameo on a 920-px scan would be padded to a 52-px box and prompted as a different subject. A tight box plus a part-preferring selector is how an attached cloud, flame or leaf leaves the silhouette; the padded box still stays far short of the name bar. |
| `--merge-gap` | `0` (no merging) | `0.008` | Boxes that overlap or sit within 0.8% of the image apart are one creature grounded twice, so they prompt once as their union. Merging is transitive (body / cloud / ball → one rectangle) and runs *before* the pad, so padding can never be what makes two animals share a prompt. The merged rectangle is **added** to the grounded boxes, never a replacement: in a Tag Team painting each animal keeps its own prompt beside the one that holds both. A cameo further away keeps its own prompt. |
| `--select` | `best` | `largest` | Per box, take the **widest** candidate whose IoU score is within `--slack` (0.15) of the best, not the best-scored one. SAM's three outputs are roughly sub-part / part / whole, and on a clean painting the best-scored candidate is often a wing or half a body. A candidate covering ≥ 90% of its own prompt is skipped: over plain sky that rectangle is the background, and the hover would lift nothing but it. |

`choose_confident_candidate` holds that last rule, and it is the *same* rule
`scripts/build-clean-art-figure-masks.py` uses — it imports it from the artwork builder
instead of carrying a second copy. So `build-artwork-figure-masks.py --jsonl … --out …`
with no other option produces the prompts, the candidate and the cleanup of every run
before this change; `--box-pad`, `--merge-gap` and `--select` are only for moving one of
the three on its own, and any one of them counts as asking for the creature box in the
cleanup (a padded prompt whose cleanup still dropped the part would be the old bug with
new flags). Both fractions are validated to `0..0.25`: a `--box-pad` of 0.9 asks to prompt
the whole painting, and the part checks would then grade a mask against a box no creature
ever filled.

### Cleanup that keeps attached parts

`clean_mask` still fills interior background components up to 5% of the mask area,
still closes one 3×3 pass, and still drops components under
`max(32 px, 0.2% of the largest)` — that is what keeps Lampent glass solid and
Noivern foil specks gone. Both extra rescues below apply **only to a run that was given
creature boxes** (`--whole-creature`, plus a `--jsonl` to read them from). A run without
them judges every island on size alone, which is what every mask on the CDN was cut with.
An island *under* the area floor is dropped only when it is neither

- within `max(4 px, 0.8% of the scan height)` of the kept body **and** at least
  `max(16 px, 0.1% of the body)` (a part clipped along a thin neck; both floors matter
  because foil speckle hugs the silhouette edge, so nearness alone is not evidence of a
  part, and 16 px on a 2000-px scan is negligible litter), nor
- between 1% and 25% of the main body **and** wholly inside one creature box (a leaf,
  ear or flame the prompt itself asked for). The box that holds the island is the one
  that counts, not the union of the row's boxes, so foil between two grounded animals
  stays litter; the upper share stops a patch of painted water the size of a second
  creature being adopted as a part of the first.

The same boxes buy the opposite ruling, on an island *over* the area floor: a piece whose nearest
pixel is more than 6% of the scan height (`FAR_FRAGMENT_CARD_FRACTION`) from the largest body is
dropped whatever its size, unless a padded box claims it. A chunk of the rules bar or of the
ability box is large enough to survive on size alone and too far from the creature to be a limb,
which is why Walking Wake carries a loose island in the lower right and Zacian a band under the
body. Without boxes the reach rule never runs, so a Tag Team's second animal — which the size rule
kept, and which the prompt asked for by name — still lifts with the first: the rule needs the
prompt to tell a far part from a far fragment.

To read either rule the cleanup needs the boxes, so
`scripts/clean-figure-masks.py` takes `--jsonl` and the same `--box-pad` / `--merge-gap` /
`--whole-creature` options and calls the builder's own `prompt_boxes` — retro-cleaning a
directory must compute what the build computed, not an approximation of it. Without the
flag the cleaner never loads the boxes and behaves exactly as before.
`--workers 1` cleans in the calling process instead of a pool; more workers use the pool,
which is what the 45-second run over 10,276 masks used, and every job carries its own
row's figures, so a worker needs nothing the parent process happened to set.

### Output directories

The builder and the cleaner take `--objects`/`--out` and `--src`/`--out`, refuse to run when
the destination resolves to the directory they read (and name the flag that was actually
given), and resume from their own output — both skip a
destination that already holds bytes, so rebuilding into the source used to report a
finished run while changing nothing. The grounding job and the builder default to the same
`scripts/out/qwen-artwork-figures.jsonl`, never `/tmp`: a resume file in a tmpfs can be
evicted between two runs, and the pair is documented as two commands with no paths.
`qa-figure-masks.py` refuses a `--report` or `--pass-list` equal to its own `--jsonl`,
because it reads every row before it opens an output and would otherwise turn the catalog
into the report while reporting success.

### Suspect checks

`qa-figure-masks.py` reports these per version. They measure the mask against the box,
the picture and its own outline, so a silhouette that lost a part cannot score well by
agreeing with its prompt. Thresholds are named constants at the top of that file.

They are measurements first and gates second: without `--enforce` a suspect version passes
or fails exactly as it did before this section existed, and a mask that will not decode — or
a measurement that cannot run, because its scan is missing or truncated — is written to its
own report row (`decode:…` in `reasons`, the exception name in `parts_error`) while the rest
of the catalog is still measured. One unreadable WebP in 10,276 is a row, not an aborted pass.

| Check | Measurement | Fires when | Why that number |
| --- | --- | --- | --- |
| `box-undershoot` | mask bbox vs box | a side stops ≥ 8% of the card short of the box, or ≥ 20% of the box's own span | a quantization hair is under 1%; a head, tail or cloud is a stretch of the box |
| `tight-edge` | reach along each box side | the box sits within 1% of the picture edge (so it cuts the creature) and the mask covers under half of that side | a creature cut by the frame must be painted to the frame |
| `underfill` / `box-rectangle` | mask area / box area | < 25% (single box) or < 15% (union of several), > 95% | a creature fills a quarter of the box it was grounded in; a 95% fill is a rectangle, which is how 859 BiRefNet masks had to be suppressed by hand |
| `colour-cluster` | 4 k-means clusters in Lab over the box, sampled to no more than 256 a side and read whole under 512 px | a cluster of ≥ 6% of the box is < 15% covered **and** ≥ 50% of it lies past an edge the mask stops short of **by over 1% of the card**, while the dominant cluster is > 60% covered | the answer that only followed one colour. The "past an edge" clause is what keeps the painted sky in a box's corners from reporting as a lost part, and the 1% keeps a one-pixel overshoot of a complete mask from reporting either. A stride that could skip a 3-px flame tip would defeat the only check that looks for a lost part by its colour, so a box up to 512 px a side is read whole |
| `ragged-edge` | perimeter² / area | > 60 | scale-free: a disc is 12.6, a square 16, a creature with limbs in the 30s–40s, a jagged foil edge starts at 60 |
| `many-components` | connected components | > 6 | one creature is a handful of islands after cleanup |
| `fragmented-area` | area living in components < 5% of the mask | > 20% | the Majestic Dawn 3/100 blob is mostly shards; two figures are not |
| `outside-frame` | margin to the picture edge | < 1.5% of the card, **on a side the box is not itself at** | leftovers are full card scans, so a silhouette in that strip ran off the painting onto the card border and spills over the neighbouring tile on hover. A side where the grounding box touches the picture is the card cutting the creature, which is `tight-edge`'s business — blaming the mask for a margin the prompt never had would fire on every full-bleed art. The illustration window is not in the JSONL, so the card edge stands in for it: a mask that stops inside the frame but over the *window* is not named. |
| `lost-part` | `lost_vs_previous` against `--previous-masks` | > 10% of the served silhouette is gone | a rebuild that drops a tenth of what is live changed the creature rather than tidied its edge |
| `text-under-mask` | with `--rects`: opaque area outside the version's picture window, over its total opaque area | > 3% (`MAX_TEXT_UNDER_MASK`), and only for a full-art version | the card prints its name, attacks and rules *over* a full-art painting, so a silhouette that reaches into that band lifts print with the creature. A window edge placed by eye is good to about one percent of a silhouette; a line of attack text is several. On a window card the print sits outside the art already, so its mask has nothing here to report |
| `covers-card` | opaque area / scan area | > 55% (`MAX_COVERS_CARD`) | the whole-card twin of the per-box `underfill`: a hover that lifts most of the frame lifts the frame. Walking Wake's Ancient-badge piece is this — a chunk of background with no box of its own to blame |
| `straight-side` | with `--rects`: the longest unbroken line of silhouette within 2 px of a window side that does not continue past it, over that side's length | > 25% (`MAX_STRAIGHT_RUN`), unless the silhouette is the window (`WHOLE_WINDOW_SHARE`) | a creature squared to the frame's edge is background that came with it, which is Raikou's right side. A round body may graze the same edge at one point, and a mask that runs *past* the edge has no side there at all — that is `text-under-mask`'s business |

The report line gains every measurement plus `"suspect"`, and the run ends with one line per
check: count and share of the rows. A check whose enabling option was not given prints
`not measured for N rows` rather than a zero, which would read like a clean catalog. A check that
was asked for and still found most rows unread — `text-under-mask` and `straight-side` only see a
version the rectangle file named a window for — divides by the rows it read and says so on the line.

| Option | Effect |
| --- | --- |
| `--report-only` | measure and write the report; the `--pass-list` file is left untouched. With it, `--pass-list` becomes optional (without it the gate refuses to start rather than deciding silently), and `--enforce` with it is refused: asking to gate a run that cannot write a decision means nothing. |
| `--enforce` | a suspect version fails: the pass list holds only versions failing no check, suspect or legacy. **Off by default** — nothing about today's uploads changes until the counts on the live set are read. |
| `--cards DIR` | read the leftover scans; enables `colour-cluster`. |
| `--previous-masks DIR` | enables `lost-part`. |
| `--rects FILE.jsonl` | the picture windows; enables `text-under-mask` and `straight-side`. The same file `clean-figure-masks.py --rects` cuts with, and picked the same way — by the card the `--jsonl` row says its mask was drawn on — so a report and a clip agree by construction. Refused if it is not a file. |
| `--rect-cards FILE.csv` | the `ct_id → version, layout, image` list for a rect record that carries no version of its own, and the card a scan file belongs to. `--cards` is the scans directory, so the version list needs its own name here. |

Calibrate before enforcing: measure the live set without touching any pass list, then
rebuild a slice into a new directory and compare it against what is served.

### Printed text under the silhouette

A full-art card paints its creature under its own name line and its attack text; a window card
(Amazing Rare, and every regular half-art frame) prints its text outside the art. So on a full-art
version the silhouette SAM was handed contains print, and the hover lifts the text with the
creature — a grey slab of rules box floating over the tile. `clean-figure-masks.py --rects` cuts
each full-art mask to the rectangle its painting is visible through, and the gate measures how much
print a mask is still carrying.

The rectangle comes from the cards, not from the mask, because several cards share one artwork and
one card's measurement is one card's margin. A record is `{ct_id, version, layout, usable,
rect: {x, y, w, h}, scan_file}` in thousandths of the scan, where `scan_file` is the path of the scan
the rectangle was measured on — and may be missing entirely — while `version` and `layout` may be left
to `--cards FILE.csv`, whose header carries `ct_id,version,layout,image`. A silhouette is drawn in the
frame of one scan, so a version's rectangle is the record that answers for *that* scan, looked for in
this order and stopping at the first hit: the record whose `ct_id` is the grounding row's, compared as
text, since a row quotes it and a record writes it a number; the record whose `scan_file` has the base
name of the row's `image_key` (with or without its extension, either case, a directory or none); and
the record of the card in `--cards` whose `image` is that same file, which is how a measurement that
lost its own path is still known to belong to this card. Only when none of the three answers does it
fall back to the median of the version's usable records, and only while every edge of theirs agrees
within `RECT_EDGE_SLACK` — 40 thousandths of the scan, about one printed text line on a 1180-px scan,
which is far more than two readings of one scan differ by and less than two printings of one painting
do. A version with no usable rectangle, or whose cards disagree with no scan to settle them, is written
whole and counted in the run's `not_clipped=` line: a cut placed between two answers that far apart is
wrong on both. The run prints how many versions got a window at all (`windowed=`) and which rule placed
each of them — `by_scan=` its own frame, `by_agreement=` the middle of its cards, `not_clipped=`
neither.

What the clip does, in order: clean the mask as the builder would, hard-cut everything outside the
window, clean **again** (the cut detaches flakes that the print below the picture was holding to the
creature by four pixels of paint, and an island the size rule kept for being near them is litter the
moment they are gone), cut once more so the second clean cannot lean a pixel back over the edge, and
fade the rows it moved away from the figure out to nothing — at each of the two ends the row the window
starts on emptily, the next one eased, and the first row beyond the fade not touched at all.

The cut and the fades both run on the window moved by `--clip-margin`, default
`CLIP_MARGIN_THOUSANDTHS` = 12 thousandths of the card. A card's last attack or ability row is
printed *inside* its illustration, so a cut on the frame's own bottom edge leaves the top of that row
on the silhouette, and its name and HP are printed over the top of a bleed painting, so a cut on the
frame's own top edge leaves the bar's letters on every ear and horn that reach into it. 12 is above a
printed line, below the belly of a creature that reaches the bottom of its painting and below the ears
of one that reaches the top. Neither fade has a depth of its own: each is the lift of its own edge,
because the rows a cut takes away from a figure were a line of print and not the edge of a drawing. So
`--clip-margin 0` is a hard cut on the frame's edges and nothing else — its last kept row at each end
is the creature's own bottom, or the top of its head, and easing either would shave it — and an end of
the frame that is already an end of the card moves and fades nothing either, since no text is printed
beyond it. The left and right of the window are hard always: on a bleed card they are the card's own
edges, where the figure genuinely continues off the scan rather than a line of print it was drawn under.

Only a full-art version is cut. On a window card the print never sat on the painting, so the clip
would only shave a mask that is already right; those versions still get their rectangle in the
report, which is what `straight-side` reads.

`--clip-only` cuts without cleaning, for a directory that is already served. Running the whole
clean-up over the live set changes cards that need nothing — a framed Squirtle lost the flowers it
stands on and a Pikachu gained body, both because the mask on the site answers the question an earlier
procedure was asked, not this one. A clip-only run reads each mask exactly as it is, cuts it to its
window with the same two moved ends and the same fades, drops the pieces *this cut* separated from the
body that are under `LOOSE_PIECE_SHARE` (2%) of it, and copies every mask it has no window for byte
for byte — so a version on a window card, an unmeasured card, or a file that never names it comes back
the same file it went in as. A piece that was already detached in the served mask is left alone: it is
a part an earlier build chose, and this run has no licence to reconsider it. The mode needs `--rects`,
since with no window to cut to it would only be a copy.

`--rects` refuses to run without an explicit `--out`, so a first clip cannot land on
`figure-masks-clean/` by default, and a run that passes no `--rects` writes byte-for-byte what it
wrote before the option existed. Nothing here measures a card: the rectangle file is read by all
three jobs and written by whatever placed the text bands, and a record whose `usable` is false is a
card left alone. As a sanity check on such a measurement, `market/src/art-cut.js` keeps the band the
site shows a bleed painting in on a single-row tile — `ART_CUT_BLEED_THUMB`, top 0.157 and height
0.456, i.e. 157..613 of a thousand — which is the same stretch of card the painting is visible
through once the name bar above it and the attack text below it are left out. The commands, in the
order they run, are at the end of the retro-clean examples.

```sh
# one JSONL line per version with every measurement, plus the suspect counts
python3 scripts/qa-figure-masks.py --report-only \
  --jsonl scripts/out/qwen-artwork-figures.jsonl \
  --masks /home/nez/data/pokoin-leftovers/figure-masks-clean \
  --cards /home/nez/data/pokoin-leftovers/objects \
  --report scripts/out/figure-masks-suspects.jsonl

# the prompt geometry, into a directory that is not the one it reads; the two jobs that
# ship masks pass no flags at all, so they keep building what they built before
python3 scripts/build-artwork-figure-masks.py \
  --whole-creature \
  --jsonl scripts/out/qwen-artwork-figures.jsonl \
  --objects /home/nez/data/pokoin-leftovers/objects \
  --out /home/nez/data/pokoin-leftovers/figure-masks-whole --limit 400

python3 scripts/qa-figure-masks.py \
  --jsonl scripts/out/qwen-artwork-figures.jsonl \
  --masks /home/nez/data/pokoin-leftovers/figure-masks-whole \
  --cards /home/nez/data/pokoin-leftovers/objects \
  --previous-masks /home/nez/data/pokoin-leftovers/figure-masks-clean \
  --report scripts/out/figure-masks-whole-qa.jsonl \
  --pass-list scripts/out/figure-masks-whole-pass.txt
```

A directory of already-built masks can be retro-cleaned with the same rule, so the two can
be compared without a second inference run — `--workers 1` cleans in the calling process,
which is what a handful of dozen masks wants, and a whole directory wants the pool:

```sh
python3 scripts/clean-figure-masks.py --whole-creature \
  --jsonl scripts/out/qwen-artwork-figures.jsonl \
  --src /home/nez/data/pokoin-leftovers/figure-masks \
  --out /home/nez/data/pokoin-leftovers/figure-masks-whole-clean
```

The clip of a whole catalog is the same job with `--rects`, and it writes a directory that is new.
So the order of work on the live set is: measure the rectangles into `picture-rects.jsonl` — one
record per card, each carrying its own `version`, `layout` and the `scan_file` it was
measured on, `usable` false wherever the text line could not be placed. A record that leaves the first
two out reads them from `--cards FILE.csv`, the card list the measurement was run over; nothing in this
repository writes either file.
Then

```sh
# 1. clip the served set *without* re-cleaning it, into a NEW directory: a mask with no window
#    of its own is copied, so only the cards that need the cut are the cards that change
python3 scripts/clean-figure-masks.py --clip-only \
  --jsonl scripts/out/qwen-artwork-figures.jsonl \
  --src /home/nez/data/pokoin-leftovers/figure-masks-clean \
  --out /home/nez/data/pokoin-leftovers/figure-masks-clipped \
  --rects scripts/out/picture-rects.jsonl

# 2. clean with the clip into a NEW directory, for a slice that wants today's whole rule rather
#    than a copy of the served mask; the served set is never written by this step either
python3 scripts/clean-figure-masks.py --whole-creature \
  --jsonl scripts/out/qwen-artwork-figures.jsonl \
  --src /home/nez/data/pokoin-leftovers/figure-masks \
  --out /home/nez/data/pokoin-leftovers/figure-masks-clipped-clean \
  --rects scripts/out/picture-rects.jsonl

# 3. measure both directories with the same rectangles: before is what the print costs,
#    after is what the clip took off, and `windowed=`/`by_scan=`/`by_agreement=`/`not_clipped=`
#    say how many versions got a window, which rule placed it, and which were left whole
python3 scripts/qa-figure-masks.py --report-only \
  --jsonl scripts/out/qwen-artwork-figures.jsonl \
  --masks /home/nez/data/pokoin-leftovers/figure-masks-clean \
  --cards /home/nez/data/pokoin-leftovers/objects \
  --rects scripts/out/picture-rects.jsonl \
  --report scripts/out/figure-masks-before.jsonl
python3 scripts/qa-figure-masks.py --report-only \
  --jsonl scripts/out/qwen-artwork-figures.jsonl \
  --masks /home/nez/data/pokoin-leftovers/figure-masks-clipped \
  --cards /home/nez/data/pokoin-leftovers/objects \
  --rects scripts/out/picture-rects.jsonl \
  --report scripts/out/figure-masks-after.jsonl

# 4. look at both: the /artwork board of solid/ (see "Where to see before / after"), on the
#    versions the after report still names, each card wearing the before mask and the clipped one
```

Only then, on the versions whose pair looks right on the board, is the clipped directory copied over
`figure-masks-clean/` — the folder the CDN serves and `scripts/upload-figure-masks-loop.sh`
rsyncs from. The clip writes no live path and `--report-only` writes no pass list, so nothing above
this line can reach a card.
`--clip-margin` stays in the cleaner: the gate measures `text-under-mask` against the rectangle's own
edges, and moving either of them inward can only take print off, never argue that a line the mask still
carries inside the painting is outside it.
`straight-side` reads the window of an *unclipped* mask: a silhouette the clip cut square to its top or
its bottom edge is straight there by construction, so read that check from the before report and
`text-under-mask` from the after one.

### Tests

`scripts/build-artwork-figure-masks.test.py` carries every test of this section: the prompt
geometry, the candidate choice, the cleanup's two box rescues, the retro-cleaner's rows and
jobs, the gate's part checks, and the cut-out pass — its Lab conversion against three reference
colours, each colour measure on a picture made to tell a recolour from a bright scan, and the
percentile table. It loads each script once by path — a hyphenated file name
geometry, the candidate choice, the cleanup's two box rescues and its far-fragment reach, the
retro-cleaner's rows and jobs, the gate's part checks, and the clip — the picture windows
(reading a record, the record of the card a grounding row is — its number written as text on one side
and a number on the other, its scan named as a bare file against a path — the middle of several cards
of one version, the slack that says they disagree, the card list naming a version a record omits,
thousandths becoming pixels), the cut itself (outside the window transparent, inside kept as grey as it
was, each ramp reaching only the columns inside, the margin moving both ends and both ramps without
emptying a window, and moving neither end where the frame is already an edge of the card), the
re-clean that drops the flake the print was holding, a disagreement leaving the mask whole and counted,
a measurement that answers with the whole card refused before a byte is written, a clip-only run that
copies what it cannot place and changes a placed mask only
outside its window and in its ramp, a run without `--rects` writing the same bytes the old writer
wrote, and `text-under-mask` / `covers-card` / `straight-side` on masks built to name each threshold.
It loads each script once by path — a hyphenated file name
is not importable, which is also why the cleaner's pool is tested through the job tuple and
`--workers 1` rather than through a worker — and it runs on synthetic masks and temporary
directories: no model, no SAM, no database, no leftovers replica.

```sh
python3 scripts/build-artwork-figure-masks.test.py           # from the repository root
cd scripts && python -m unittest build-artwork-figure-masks.test.py
```

### Review board

`solid/src/pages/ArtworkHover.jsx` is unchanged: it renders static case arrays and has no
way to load generated data, so it cannot show suspect rows as they stand. Wiring a report
into that page is a separate change.

## Withdrawing a generated cut-out

A generated cut-out is only in `market/src/figure-cutouts-manifest.js`, and that file is
written from a directory of WebP files, so deleting the manifest entry alone is not durable:
the next regeneration reads the same directory and puts it back. The withdrawn list is.

1. Add the version to `scripts/data/figure-cutouts-withdrawn.txt`: `v123456`, a tab, `#` and
   the card name. The generator refuses a line it cannot read as a version, so a typo stops
   the run instead of quietly withdrawing nothing.
2. Regenerate the manifest with the usual command
   (`node scripts/generate-figure-cutouts-manifest.mjs --dir <figure-cutouts> --rev <heal-N>`).
   The list is subtracted on every run, whatever is in the directory.
3. `artworkFigureCutoutSrc` now returns nothing for that version, so the album hover falls
   back to the plain silhouette of `figure-masks-clean/` (and to no hover at all for a
   version whose legacy mask is already suppressed).

`market/src/art-layout.test.js` fails while a withdrawn version is still in the shipped
manifest, which is what makes step 2 part of the change. A version leaves the list only when
its cut-out has been regenerated and looked at.

## Which printings a cut-out fits

A cut-out is one card's picture. It is drawn on one scan and then served to every printing
that CLIP gathered into the version, and those printings are not always the same painting:
a gold, a rainbow and a shiny frame are the same creature to a similarity model while being
different art on the table, and a reprinted card can carry a re-drawn picture. `--dir` of WebP
files cannot tell the two apart, so withdrawal is too blunt an answer: it takes the cut-out
from the printing it was drawn on as well.

`scripts/qa-figure-masks.py` gains a second job — `--cutouts DIR`, `--members FILE.csv`,
`--cards DIR`, `--member-report OUT.jsonl`, and optionally `--jsonl` naming the scan each cut-out
was generated from — and it measures instead of guessing. `--members` is a CSV of the printings sharing a
version with at least the columns `ct_id,version,image,name`, where `image` is the scan file name
under `--cards` — the same name the grounding row's `image_key` uses. For every member whose scan
and cut-out both exist, one JSONL line carries `version`, `ct_id`, `name`, `owner` — the grounding
row's claim about which printing the picture came from, read by id and by file name, or `null` when
no row is known — and the numbers below, taken with the scan resized to the cut-out. The claim is
written so a run can be read back; it decides nothing, because the printing named there is often a
recoloured one whose cut-out fits neither it nor anyone else.

| Measurement | What it is | Reads as |
| --- | --- | --- |
| `colour_diff` | mean absolute RGB difference over the cut-out's opaque pixels, 0..1 | the picture behind the silhouette is not this picture — and so, just as strongly, is a brighter scan of the picture that is |
| `chroma_diff` | mean distance between the two pictures in the Lab `a`/`b` planes, over 128 | the colours apart from the light on them: a recoloured printing moves here, a lamp hardly does |
| `hue_shift` | mean angular hue difference, 0..180, weighted by the smaller of the two saturations, over pixels where both carry colour; `null` when fewer than 5% of the figure do | which creature is painted. A gold figure on a normal card keeps the lightness and moves the hues, so distance alone cannot see it |
| `scan_sat`, `cut_sat` | mean HSV saturation of the scan and of the cut-out, over the same pixels | a foil washes a picture out and a recolour deepens it; the pair says whether a hue answer means anything at all |
| `scan_hue_spread` | circular standard deviation, in degrees, of the scan's hues over its coloured pixels | a rainbow printing paints the creature in every hue and stays pastel; a gold one is yellow throughout |
| `edge_support` | share of the silhouette's outline pixels in the upper 45% that come within 2 px of a strong scan edge (gradient above the scan's 80th percentile) | the shape was cut from this scan |
| `coverage` | opaque share of the frame | an alignment check on the pair |

Every colour number comes out twice, over the whole figure and over its upper 45% with the suffix
`_top`: the head and shoulders live there, and the lower half of a window layout is text.

A printing whose figure is a different creature scores high on `colour_diff` and on `hue_shift`, and
its outline lands on nothing. A scan of the right creature under a lamp scores high on
`colour_diff` alone: the hues stay where they were and the strokes still agree. That is why the
colour numbers sit beside the distance rather than behind it, and why a measure flat across a run
tells you about the measure and not about the cards. `--workers` splits the cut-outs across
processes; the row order is version then id either way, and members whose scan cannot be read get a
line with `error` while the run continues. The run writes only that report, never a pass list, and
ends with the 10th, 50th, 90th and 97th percentile of every measurement over all cards measured —
one row per measurement, the printing the grounding file names sitting in the same column as the rest:

```sh
python3 scripts/qa-figure-masks.py \
  --cutouts /home/nez/data/pokoin-leftovers/figure-cutouts \
  --members scripts/out/figure-cutout-members.csv \
  --cards /home/nez/data/pokoin-leftovers/objects \
  --jsonl scripts/out/qwen-artwork-figures.jsonl \
  --member-report scripts/out/figure-cutout-members.jsonl \
  --workers 8
```

Then the card-level list, in the order the work actually happens:

1. Measure the versions in question and put the report somewhere the numbers can be read.
2. Lay the suspect members out as a sheet — the scan, the cut-out, the cut-out over the scan —
   and look at it. A measurement nominates a card; a person decides about it.
3. Add that card's `ct_id` to `scripts/data/figure-cutouts-denied-cards.txt`: the id, a tab,
   `#` and the card name. The generator refuses a line it cannot read as an id, and refuses a
   missing file rather than reading it as an empty list.
4. Regenerate both modules, so the list reaches the site:

   ```sh
   node scripts/generate-figure-cutouts-manifest.mjs \
     --dir /home/nez/data/pokoin-leftovers/figure-cutouts \
     --rev heal-10
   ```

   That writes `market/src/figure-cutouts-manifest.js`, then
   `market/src/figure-cutouts-denied.js`. The manifest lists which versions have a cut-out and
   nothing else: which printings wear it is the card list's job.
5. The site stops drawing that cut-out: `artworkFigureCutoutSrc` returns nothing for a denied
   printing, and the hover falls back to the plain silhouette of `figure-masks-clean/`. Every
   printing the list names is refused, including the one the grounding row says the picture was
   generated from. That row is a record of which scan was fed to the generator, not a measurement
   of whom the result fits, and the measurement that puts a neighbour on the list usually puts that
   row there too. Gold, rainbow and ghost foils are refused a cut-out by the rarity veto before the
   list is read, so they never need a line.

`market/src/art-figure-mask.test.js` fails while a card in the list is missing from the
shipped set, which is what makes step 4 part of the change. A card leaves the list only after
its scan has been measured against the cut-out again.

No page reads the member report: `solid/src/pages/ArtworkHover.jsx` renders static cases and takes
generated data nowhere, so the sheet of step 2 is put together from the rows by hand.

## BiRefNet full-catalog pass (`biref-4`) & 3D hover pop-out (2026-12-17)

The SAM 2.1 small (`clean-2`) pass left systematic failures across ~63% of masks
(chopped flames like Quilava, hollow interiors like Starmie's ruby core and
Kabuto's underside, and jagged sky leaks like Quagsire GL).

The GPU builder (`silhouette-audit/build-birefnet-figure-masks.py` on nezopt /
MyBook) replaces all live non-trainer masks in `figure-masks-clean/` using
`ZhengPeng7/BiRefNet` (1024×1024 fp16):

1. Crops strictly to each card's exact per-era `artCutFor(card, 'album')` box so
   card borders, `STAGE` bars, and captions never leak into the foreground mask.
2. Runs an automatic Pass 2 padded-context retry (`+11%` bottom, `±2%` sides/top)
   clipped strictly back to `art_box` whenever limbs touching the bottom border
   lose recall vs the previous mask.
3. Guards against shiny holo full-frame floods by falling back to a 25%-hole-filled,
   anti-aliased SAM2 mask when BiRefNet floods the art window.
4. Fills enclosed interior holes up to 22% of kept area while preserving smooth
   8-bit alpha transitions on fur, flames, and aura edges.

`market/src/art-figure-mask.js` bumps `FIGURE_MASK_REV` to `'biref-4'` (uploaded
to both `pi-home` and `nespc` leftover CDN before publishing web). The album
hover effect in `solid/src/components/CardArt.jsx` and `market/src/styles.css`
upgrades to a dramatic 3D pop-out (`scale: 1.28`, `-20px` upward leap, live
pointer-tracked 3D perspective tilt + parallax, counter-moving soft cast shadow,
receding bokeh backdrop, and `z-index: 30` so popped figures clear the frame
and neighboring tiles).

## Reviewed overrides (2026-12-26)

Some silhouettes cannot be fixed by a rule that holds for every card, and two of them were
repaired by hand into files no script could produce. A repair belongs in the repository as data,
so the mask can be rebuilt: `scripts/data/figure-mask-overrides.jsonl` holds one JSON object per
line, one line per version, and `scripts/build-artwork-figure-masks.py` reads it on every run. A
version with a row there is built from that row and its grounding row is not used at all.

The builder takes `--overrides FILE` (default `scripts/data/figure-mask-overrides.jsonl`) and
`--no-overrides`, which ignores the file and builds every grounding row. A row is validated when
the file is read, before any checkpoint loads, and a row that cannot be read stops the run with
its line number and what is wrong with it: a row written with the grounding file's name for its
scan, an unknown key, a missing `version`, `scan_file` or `note`, a box or an ellipse reaching
past the card, an ellipse whose `rx` or `ry` is not above zero — judged as a radius before it is
judged as a place, so a shape written as two corners is not reported as a centre off the card — a
fade whose two ends are the other way round, a row that prompts nothing and places nothing, or a
version that appears twice.

| Field | Required | Meaning |
| --- | --- | --- |
| `version` | yes | the CLIP artwork version whose mask this row builds, and the file name it is written under |
| `name` | no | the card, for whoever reads the file afterwards |
| `note` | yes | plain words for why the row exists — which model failed and on what — because the row is a decision and not a knob |
| `scan_file` | yes | the scan under `--objects` to build from — the name the rectangle records use for it, where a grounding row uses `image_key`. The grounding row's scan is not consulted, so a row can move the silhouette onto a sharper printing of the same painting |
| `sam_model` | no | `"small"` (`facebook/sam2.1-hiera-small`) or `"large"` (`facebook/sam2.1-hiera-large`). Absent means the builder's default, which is still whatever `POKOIN_SAM2_MODEL` names. A checkpoint the run has not loaded is read the first time a row asks for it, once per run, and never at all if no row does |
| `select` | no | `"best"` or `"largest"`, the two candidate rules of the command line. Absent means what `--select` says |
| `coordinate_space` | no | `full_card_1000` is the only value, and the only one accepted |
| `figures` | yes, unless `shapes` is there | `{label, box: [x0, y0, x1, y1]}` prompts, exactly as a grounding row writes them, thousandths of the card |
| `shapes` | no | parts placed by hand and joined onto the SAM answer: `{"ellipse": [cx, cy, rx, ry], "fade_top": [y0, y1]}`, every number a thousandth of the card — x of its width and y of its height, since a card is not square and an ellipse has to stay round on the painting. `fade_top` is optional: the shape's alpha is 0 at and above `y0`, 1 at and below `y1`, linear between, which is how a part that reaches under the printed name line fades in instead of starting on a hard row. Shapes are joined by taking the larger alpha, so a shape never cuts what SAM found |
| `exclude` | no | boxes whose alpha is set to 0 after everything else, for the text or the frame a silhouette keeps lifting |
| `clean` | no | `true` or `false`, default `true`. When true the usual `clean_mask` runs on the SAM part. A row that placed a part by hand often prompted boxes too small for the cleanup to be right about, and turning it off there does not turn it off anywhere else |

The order of operations is fixed: SAM on the row's boxes, then the cleanup on that answer, then
the shapes joined on, then the exclusions emptied. Cleaning before the join is what lets a shell
thinner than the speck floor survive — a shape handed to the cleanup as part of SAM's answer is
dropped as an island — and excluding last means an emptied box takes a hand-placed shape with it.

Two flags decide what else a run touches:

```sh
# just the reviewed versions, into a directory of its own: what to run after editing a row, since
# --only-overrides without --out is refused rather than landing on the served set
python3 scripts/build-artwork-figure-masks.py --only-overrides \
  --out /home/nez/data/pokoin-leftovers/figure-masks-reviewed

# every grounding row, but each built on the sharpest scan its version has, read from a card list
# whose header carries ct_id,version,image (the same columns the rectangle code reads)
python3 scripts/build-artwork-figure-masks.py --sharpest-scan \
  --cards scripts/out/leftover-cards.csv \
  --out /home/nez/data/pokoin-leftovers/figure-masks-sharp
```

`--only-overrides` needs nothing but the reviewed rows and the scans they name: a checkout whose
grounding file `scripts/qwen-artwork-figures.py` has never produced still builds every reviewed
version and says so in one line, while a run that was not told to build only reviews is refused with
that path instead of a traceback over it.

`--sharpest-scan` answers the case a group of printings shares one silhouette and the grounding row
names the blurriest of them: for each row the run opens, it compares the scans the card list gives
that version, and builds on the one with the most pixels. The boxes are thousandths of the card, so
they land in the same place of the sharper printing; equal sizes keep the row's own scan, a scan
that is missing or cannot be read is not a candidate, and a card list that is missing is a run that
moves nothing. Nothing else about the build changes, and without the flag the chosen scan is the
row's own, byte for byte as before. An override row's `scan_file` is never replaced: the row says
which scan a person looked at, and that is part of the review.

A run ends with one line per reviewed version — `override v… model=… figures=N shapes=N` — and,
with `--sharpest-scan`, a `sharpest scan switched=N` count of the versions that moved to another
printing. The per-version progress lines are what they were.

A row is added only after a person has looked at the result on **every printing of the group**. A
mask is served to the whole version, so a silhouette that reads on the reviewed scan and lifts the
name bar on a reprint of the same painting is a defect shipped to every one of them, and the row
that carries it cannot tell the difference. Until the whole group has been read the row stays out
of the file, and the version goes on the withdrawal list instead
("Withdrawing a generated cut-out").
