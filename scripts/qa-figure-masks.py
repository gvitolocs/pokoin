#!/usr/bin/env python3
"""Quality gate for SAM figure masks before they upload to the Pi CDN.

Every successful Qwen row gets its mask inspected. Fully transparent masks
are the expected output for figure-less rows (trainer and Energy art) and
pass as "empty". Painted masks must stay a plausible Pokemon silhouette
relative to the Qwen prompt boxes:

- coverage: alpha pixels over the whole card within [min, max] coverage
  (silhouette, not whole-card blobs, not specks),
- bleed: at most `--max-bleed` of the alpha may fall outside the Qwen
  union box (SAM wandered off the creature),
- fill: at least `--min-fill` of the union box area must be alpha (SAM
  actually found the creature),
- holes: at most `--max-hole-ratio` of the silhouette may be interior
  background lakes (SAM followed the paint through translucent bodies),
- specks: at most `--max-specks` detached islands smaller than 50 px
  (holofoil texture fragments the silhouette).

Those five grade agreement with the prompt, so a silhouette that drops an
attached part of the creature scores *better* than the whole one. The missing-
part checks below measure the mask against the box, the picture and its own
outline instead: they name the versions whose silhouette is short of its box,
one-colour-only, ragged, or off the picture, and with ``--rects`` the versions
whose silhouette still holds the text printed over a full-art painting. They only
ever report; the pass list changes when ``--enforce`` is asked for. A mask that
will not decode, or a measurement that will not run, is written to its report row
and the run goes on.

The gate never edits masks; it classifies them and writes a JSONL report. The
pass list for `rsync --files-from` is written only when `--pass-list` is given
and `--report-only` is not, so a measurement run cannot change what ships.
"""
from __future__ import annotations

import argparse
import importlib.util
import json
from pathlib import Path

import numpy as np
from PIL import Image
from scipy import ndimage

BUILDER = Path(__file__).with_name("build-artwork-figure-masks.py")

# --- missing-part thresholds (docs/FIGURE_MASKS.md, "Suspect checks") ---
# G1: the silhouette may not fall short of its own prompt box. Qwen boxes one
# whole creature, so a side that stops 8% of the card short of the box has lost
# a head, a tail or an attached cloud -- a quantization hair is under 1%.
BOX_UNDERSHOOT_CARD = 0.08
# Read against the box's own span too: 8% of the card is nothing for a creature
# that fills the card, and a fifth of a small box is already a part.
BOX_UNDERSHOOT_SPAN = 0.20
# G2: a creature fills at least a quarter of the box it was grounded in (the
# Drifloon balloon fills its balloon-sized box, so a body-only mask in a
# body+cloud box underfills instead). Multi-box rows are measured against a
# union that may span two animals, so their floor is lower.
MIN_BOX_FILL = 0.25
MIN_BOX_FILL_MULTI = 0.15
# A box that is 95% alpha is a rectangle, not a silhouette -- the 859 legacy
# BiRefNet masks that had to be suppressed by hand.
MAX_BOX_FILL = 0.95
# G3: a box side within 1% of the card edge is tight against the picture: the
# creature is cut by the frame there, so the mask must reach that side over at
# least half of it. (The illustration window is not in the JSONL, so the card
# edge stands in for it.)
TIGHT_EDGE_CARD = 0.01
TIGHT_EDGE_COVER = 0.5
# G5: four Lab clusters in the box. A cluster holding 6% of the box is a body
# part, not noise; a mask that covers under 15% of one while covering over 60%
# of the dominant cluster answered for one colour only.
CLUSTER_COUNT = 4
CLUSTER_SAMPLE = 256
# Below this box side nothing is skipped: a 3-px flame tip is thinner than any stride
# that helps on a big box, and thin parts are the whole reason this check exists.
CLUSTER_FULL_RESOLUTION = 512
CLUSTER_MIN_SHARE = 0.06
CLUSTER_MISSED_COVER = 0.15
CLUSTER_KEPT_COVER = 0.60
# A side the mask falls one quantization hair short of is not a lost part, so the
# shortfall a missed colour must sit behind is measured against 1% of the card.
CLUSTER_SHORT_SIDE = 0.01
# A box is a rectangle, so its corners are painted background even when the
# silhouette is whole. An unkept colour counts only when it sits past the
# silhouette's own edge on a side where the silhouette stops short of that box:
# the Drifloon cloud above a balloon-high cut, not the sky beside one.
CLUSTER_BEYOND_SHARE = 0.5
# Ragged outline: P^2/A is scale-free -- a disc is 4*pi (12.6), a square 16, a
# creature with limbs in the 30s-40s. 60 is where a jagged foil edge starts.
MAX_ROUGHNESS = 60.0
# One creature is a handful of islands after cleanup; more is a shredded mask.
MAX_COMPONENTS = 6
# A component under 5% of the silhouette is a shard; 20% of the area living in
# such shards is the Majestic Dawn blob, not a second figure.
SMALL_COMPONENT_SHARE = 0.05
MAX_FRAGMENT_AREA = 0.20
# Leftovers are full card scans, so a silhouette inside the outer 1.5% strip has
# run off the painting onto the card border -- what spills over the neighbouring
# tile on hover.
FRAME_EDGE_MARGIN = 0.015
# G8: a rebuild that drops more than a tenth of the served silhouette changed the
# creature rather than tidied its edge.
MAX_LOST_SHARE = 0.10

# --- printed text under the silhouette (docs/FIGURE_MASKS.md) ---
# A full-art card paints its attack and rules text over the drawing, so a silhouette cut from
# the scan carries the text inside its own opaque area: the share of the mask that lies outside
# the picture rectangle is the text the hover lifts with the figure. A printed line is a few
# per cent of the card, so 3% is already a name bar, and a clean silhouette is under it.
MAX_TEXT_UNDER_MASK = 0.03
# A silhouette over more than this share of the whole scan is the card, not a Pokémon: the
# Tag Team paintings that answer for the frame, the sky and both rule bars at once. The legacy
# ``--max-coverage`` bound has always been 0.55; this is the same number, reported per version
# instead of failing the row, so a directory can be measured before anything is pruned.
MAX_COVERS_CARD = 0.55
# A silhouette edge that runs straight along the picture's own edge for a quarter of that side
# is background cut square to the window (Raikou's right-hand slab), not a creature that
# happens to lean on the frame: a round figure touches it over a pixel or two.
MAX_STRAIGHT_RUN = 0.25
# "Straight within 1 px" of the window edge: a band two pixels wide is the edge itself plus the
# one row inside it, which is the tolerance a quantized mask can be off by.
STRAIGHT_EDGE_BAND = 2
# A silhouette that is the whole window has no slab to name: its straight sides are the window,
# and ``box-rectangle`` already calls a filled rectangle what it is.
WHOLE_WINDOW_SHARE = 0.9

SUSPECT_CHECKS = (
    "box-undershoot",
    "tight-edge",
    "underfill",
    "box-rectangle",
    "colour-cluster",
    "ragged-edge",
    "many-components",
    "fragmented-area",
    "outside-frame",
    "lost-part",
    "text-under-mask",
    "covers-card",
    "straight-side",
)


def load_builder():
    spec = importlib.util.spec_from_file_location("build_artwork_figure_masks", BUILDER)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def union_box(row: dict) -> list[int]:
    # Recompute from the sanitized figures. The stored union_box predates the
    # evolution-thumbnail filter, so it can be wider than what SAM was given.
    boxes = [figure["box"] for figure in row.get("figures") or []]
    return [
        min(b[0] for b in boxes), min(b[1] for b in boxes),
        max(b[2] for b in boxes), max(b[3] for b in boxes),
    ]


def box_pixels(row: dict, width: int, height: int) -> list[int]:
    """The Qwen union box in mask pixels: the rectangle every part check reads.

    A row can carry a box past the card edge or with the corners swapped. Clamped and
    ordered here, because an out-of-picture slice reads as an empty one, and an empty
    measurement is a NaN the report cannot hold.
    """
    x1, y1, x2, y2 = union_box(row)
    left, right = sorted((x1, x2))
    top, bottom = sorted((y1, y2))
    ix1, ix2 = [int(round(min(max(v, 0.0), 1000.0) * width / 1000)) for v in (left, right)]
    iy1, iy2 = [int(round(min(max(v, 0.0), 1000.0) * height / 1000)) for v in (top, bottom)]
    return [ix1, iy1, max(ix2, ix1 + 1), max(iy2, iy1 + 1)]


def alpha_box(on: np.ndarray) -> list[int] | None:
    """The silhouette's own rectangle, or None for a fully transparent mask."""
    rows = np.flatnonzero(on.any(axis=1))
    cols = np.flatnonzero(on.any(axis=0))
    if not rows.size or not cols.size:
        return None
    return [int(cols[0]), int(rows[0]), int(cols[-1]) + 1, int(rows[-1]) + 1]


def mask_metrics(alpha: np.ndarray, row: dict, builder) -> tuple[dict, list[str]]:
    total = float(alpha.size)
    on = alpha > 0
    coverage = float(on.sum()) / total
    reasons: list[str] = []
    metrics = {"coverage": round(coverage, 4)}

    figures = row.get("figures") or []
    if not figures:
        if coverage > 0.001:
            reasons.append("empty-row-has-alpha")
        return metrics, reasons

    width, height = alpha.shape[1], alpha.shape[0]
    ix1, iy1, ix2, iy2 = box_pixels(row, width, height)

    inside = on[iy1:iy2, ix1:ix2]
    box_area = float((iy2 - iy1) * (ix2 - ix1))
    fill = float(inside.sum()) / box_area
    bleed = float(on.sum() - inside.sum()) / max(float(on.sum()), 1.0)
    metrics["fill"] = round(fill, 4)
    metrics["bleed"] = round(bleed, 4)

    on_area = max(float(on.sum()), 1.0)
    filled = ndimage.binary_fill_holes(on)
    metrics["holes"] = round(float((filled & ~on).sum()) / on_area, 4)
    structure = np.ones((3, 3), dtype=int)
    labels, count = ndimage.label(on, structure=structure)
    if count:
        sizes = np.bincount(labels.ravel())[1:]
        metrics["specks"] = int((sizes < 50).sum())
    return metrics, reasons


def to_lab(rgb: np.ndarray) -> np.ndarray:
    """sRGB 8-bit to CIE Lab (D65), numpy only -- no colour library needed."""
    c = rgb.astype(np.float64) / 255.0
    c = np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)
    xyz = c @ np.array([
        [0.4124564, 0.3575761, 0.1804375],
        [0.2126729, 0.7151522, 0.0721750],
        [0.0193339, 0.1191920, 0.9503041],
    ])
    xyz = xyz / np.array([0.95047, 1.0, 1.08883])
    f = np.where(xyz > 216.0 / 24389.0, np.cbrt(xyz), (841.0 / 108.0) * xyz + 4.0 / 29.0)
    x, y, z = f[..., 0], f[..., 1], f[..., 2]
    return np.stack([116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)], axis=-1)


def lab_clusters(lab: np.ndarray, count: int, iterations: int = 8) -> np.ndarray:
    """k-means in Lab with a fixed dark-to-light start, so the report repeats."""
    flat = lab.reshape(-1, 3)
    if flat.shape[0] < count:
        return np.zeros(flat.shape[0], dtype=int)
    order = np.argsort(flat[:, 0], kind="stable")
    seeds = flat[order[np.linspace(0, order.size - 1, count, dtype=int)]]
    labels = np.zeros(flat.shape[0], dtype=int)
    for _ in range(iterations):
        distance = ((flat[:, None, :] - seeds[None, :, :]) ** 2).sum(axis=2)
        labels = distance.argmin(axis=1)
        for k in range(count):
            picked = labels == k
            if picked.any():
                seeds[k] = flat[picked].mean(axis=0)
    return labels


def cluster_stride(shape) -> int:
    """How far apart the colour samples sit.

    A box up to ``CLUSTER_FULL_RESOLUTION`` a side is read whole -- this is the one check
    that looks for a part by its colour, and a flame tip is thinner than any stride.
    """
    span = max(int(shape[0]), int(shape[1]))
    if span <= CLUSTER_FULL_RESOLUTION:
        return 1
    return max(1, int(np.ceil(span / CLUSTER_SAMPLE)))


def cluster_cover(on: np.ndarray, rgb: np.ndarray, box: list[int]) -> list[tuple]:
    """Per colour cluster in the box: share, share the mask covers, and the
    share lying past each edge of the silhouette's own rectangle.

    ``beyond`` is [left, top, right, bottom] in that order, the order the box
    shortfall of the same name is measured in.
    """
    x1, y1, x2, y2 = box
    crop = rgb[y1:y2, x1:x2]
    mask = on[y1:y2, x1:x2]
    if crop.size == 0 or mask.size == 0:
        return []
    # The metric is a share, so a stride of a big box is enough and keeps the run to
    # the minutes-per-catalog the gate has always cost.
    stride = cluster_stride(crop.shape)
    crop = crop[::stride, ::stride]
    mask = mask[::stride, ::stride]
    labels = lab_clusters(to_lab(crop), CLUSTER_COUNT).reshape(mask.shape)
    rows = np.arange(mask.shape[0])[:, None]
    cols = np.arange(mask.shape[1])[None, :]
    painted = mask.any()
    if painted:
        kept_rows = np.flatnonzero(mask.any(axis=1))
        kept_cols = np.flatnonzero(mask.any(axis=0))
        top, bottom = kept_rows[0], kept_rows[-1]
        left, right = kept_cols[0], kept_cols[-1]
    out: list[tuple] = []
    for k in range(CLUSTER_COUNT):
        picked = labels == k
        held = int(picked.sum())
        if not held:
            continue
        if painted:
            beyond = [
                float((picked & (cols < left)).sum()) / held,
                float((picked & (rows < top)).sum()) / held,
                float((picked & (cols > right)).sum()) / held,
                float((picked & (rows > bottom)).sum()) / held,
            ]
        else:
            # Nothing of the silhouette reaches the box: every colour is beyond it.
            beyond = [1.0, 1.0, 1.0, 1.0]
        out.append((float(picked.mean()), float(mask[picked].mean()), beyond))
    return out


def tight_edges(box: list[int], width: int, height: int) -> dict[str, bool]:
    """Which box sides are tight against the picture (so they cut the creature)."""
    x1, y1, x2, y2 = box
    band_x = max(1, int(round(TIGHT_EDGE_CARD * width)))
    band_y = max(1, int(round(TIGHT_EDGE_CARD * height)))
    return {
        "left": x1 <= band_x,
        "top": y1 <= band_y,
        "right": x2 >= width - band_x,
        "bottom": y2 >= height - band_y,
    }


def edge_reach(on: np.ndarray, box: list[int], width: int, height: int) -> dict[str, float]:
    """Share of each box side the silhouette actually reaches (1%-of-card band).

    A side with nothing to read reaches nothing: the mean of an empty slice is a NaN,
    which is not a number the report can carry.
    """
    x1, y1, x2, y2 = box
    band_x = max(1, int(round(TIGHT_EDGE_CARD * width)))
    band_y = max(1, int(round(TIGHT_EDGE_CARD * height)))

    def covered(crop: np.ndarray, axis: int) -> float:
        return float(crop.any(axis=axis).mean()) if crop.size else 0.0

    return {
        "left": covered(on[y1:y2, x1:x1 + band_x], 1),
        "right": covered(on[y1:y2, max(x2 - band_x, x1):x2], 1),
        "top": covered(on[y1:y1 + band_y, x1:x2], 0),
        "bottom": covered(on[max(y2 - band_y, y1):y2, x1:x2], 0),
    }


def missed_clusters(clusters: list[tuple], gaps: list[float]) -> list[tuple]:
    """The box colours the mask left unpainted past its own edge.

    A colour the mask never answers for is only a lost part when it sits beyond a side
    the silhouette actually falls short of -- the painted sky in a box corner is not, and
    neither is a side short by a quantization hair (``CLUSTER_SHORT_SIDE``).
    """
    return [
        cluster for cluster in clusters
        if cluster[0] >= CLUSTER_MIN_SHARE
        and cluster[1] < CLUSTER_MISSED_COVER
        and any(
            past >= CLUSTER_BEYOND_SHARE and short > CLUSTER_SHORT_SIDE
            for past, short in zip(cluster[2], gaps)
        )
    ]


def longest_run(hits: np.ndarray) -> int:
    """The longest unbroken stretch of True in a side's contact flags.

    A run, not a count: a creature whose flank leans on the window in ten separated places
    has an edge, and a slab of background cut square to it has a straight side.
    """
    steps = np.diff(np.concatenate(([0], hits.astype(np.int8), [0])))
    starts = np.flatnonzero(steps == 1)
    ends = np.flatnonzero(steps == -1)
    return int((ends - starts).max()) if starts.size else 0


def straight_run(on: np.ndarray, rect: list[int]) -> tuple[str, float]:
    """The window side the silhouette runs straight along, and the share of it.

    For each of the window's four sides: the longest unbroken line of pixels the silhouette
    paints within ``STRAIGHT_EDGE_BAND`` of that side, over the side's own length, counting only
    the rows and columns where the silhouette *stops* there -- a body that carries on past the
    edge has no side at the window, and ``text-under-mask`` already names it.
    """
    x1, y1, x2, y2 = rect
    band = STRAIGHT_EDGE_BAND
    sides = {
        "left": (
            on[y1:y2, x1:min(x1 + band, x2)].any(axis=1) & ~on[y1:y2, :x1].any(axis=1), y2 - y1
        ),
        "right": (
            on[y1:y2, max(x2 - band, x1):x2].any(axis=1) & ~on[y1:y2, x2:].any(axis=1), y2 - y1
        ),
        "top": (
            on[y1:min(y1 + band, y2), x1:x2].any(axis=0) & ~on[:y1, x1:x2].any(axis=0), x2 - x1
        ),
        "bottom": (
            on[max(y2 - band, y1):y2, x1:x2].any(axis=0) & ~on[y2:, x1:x2].any(axis=0), x2 - x1
        ),
    }
    best = ("", 0.0)
    for side, (contacts, length) in sides.items():
        if length <= 0:
            continue
        share = longest_run(contacts) / length
        if share > best[1]:
            best = (side, share)
    return best


def part_metrics(
    alpha: np.ndarray,
    row: dict,
    rgb: np.ndarray | None = None,
    previous: np.ndarray | None = None,
    rect: list[int] | None = None,
    full_art: bool = False,
) -> tuple[dict, list[str]]:
    """Measure what the five prompt-metrics cannot see: a missing part, or extra paint.

    Returns the measurements and the list of checks the mask fails (``suspect``).

    ``rect`` is the version's picture rectangle in mask pixels, ``full_art`` whether that
    version's card prints its text over the painting: ``text-under-mask`` is only a full-art
    question, while ``straight-side`` reads the window of every layout it was measured on.
    """
    metrics: dict = {}
    suspect: list[str] = []
    on = alpha > 0
    height, width = on.shape
    if not row.get("figures"):
        return metrics, suspect

    box = box_pixels(row, width, height)
    ix1, iy1, ix2, iy2 = box
    box_w, box_h = max(ix2 - ix1, 1), max(iy2 - iy1, 1)
    box_area = float(box_w * box_h)
    fill = float(on[iy1:iy2, ix1:ix2].sum()) / box_area
    floor = MIN_BOX_FILL if len(row["figures"]) == 1 else MIN_BOX_FILL_MULTI

    bbox = alpha_box(on)
    if bbox is None:
        # An empty mask is a coverage fail already; there is nothing to measure.
        if fill < floor:
            suspect.append("underfill")
        return metrics, suspect
    mx1, my1, mx2, my2 = bbox

    gaps = [
        max(0, mx1 - ix1) / width, max(0, my1 - iy1) / height,
        max(0, ix2 - mx2) / width, max(0, iy2 - my2) / height,
    ]
    spans = [box_w / width, box_h / height, box_w / width, box_h / height]
    shares = [g / s if s else 0.0 for g, s in zip(gaps, spans)]
    metrics["box_gap"] = [round(g, 4) for g in gaps]
    metrics["box_gap_share"] = [round(s, 3) for s in shares]
    if any(g > BOX_UNDERSHOOT_CARD or s > BOX_UNDERSHOOT_SPAN for g, s in zip(gaps, shares)):
        suspect.append("box-undershoot")

    reach = edge_reach(on, box, width, height)
    tight = tight_edges(box, width, height)
    metrics["edge_reach"] = {
        side: round(reach[side], 3) for side in ("left", "top", "right", "bottom") if tight[side]
    }
    if any(tight[side] and reach[side] < TIGHT_EDGE_COVER for side in tight):
        suspect.append("tight-edge")

    if fill < floor:
        suspect.append("underfill")
    if fill > MAX_BOX_FILL:
        suspect.append("box-rectangle")

    if rgb is not None and rgb.shape[:2] == on.shape and fill >= floor:
        clusters = cluster_cover(on, rgb, box)
        if clusters:
            metrics["clusters"] = [
                [round(share, 3), round(cover, 3), [round(v, 3) for v in beyond]]
                for share, cover, beyond in clusters
            ]
            dominant = max(clusters, key=lambda cluster: cluster[0])
            if missed_clusters(clusters, gaps) and dominant[1] > CLUSTER_KEPT_COVER:
                suspect.append("colour-cluster")

    area = float(on.sum())
    if area:
        metrics["covers_card"] = round(area / float(on.size), 4)
        if area / float(on.size) > MAX_COVERS_CARD:
            suspect.append("covers-card")
        if rect is not None:
            x1, y1, x2, y2 = rect
            inside = np.zeros_like(on)
            inside[y1:y2, x1:x2] = True
            outside = float((on & ~inside).sum()) / area
            if full_art:
                metrics["text_under_mask"] = round(outside, 4)
                if outside > MAX_TEXT_UNDER_MASK:
                    suspect.append("text-under-mask")
            if float((on & inside).sum()) < WHOLE_WINDOW_SHARE * float((y2 - y1) * (x2 - x1)):
                side, share = straight_run(on, rect)
                if side:
                    metrics["straight_side"] = [side, round(share, 3)]
                    if share > MAX_STRAIGHT_RUN:
                        suspect.append("straight-side")
        structure = np.ones((3, 3), dtype=int)
        perimeter = float((on[1:, :] != on[:-1, :]).sum()) + float((on[:, 1:] != on[:, :-1]).sum())
        roughness = perimeter * perimeter / area
        metrics["roughness"] = round(roughness, 1)
        if roughness > MAX_ROUGHNESS:
            suspect.append("ragged-edge")
        labels, count = ndimage.label(on, structure=structure)
        metrics["components"] = int(count)
        if count > MAX_COMPONENTS:
            suspect.append("many-components")
        sizes = np.bincount(labels.ravel())[1:] if count else np.array([], dtype=int)
        shards = sizes[sizes < SMALL_COMPONENT_SHARE * area]
        fragment_area = float(shards.sum()) / area
        metrics["fragment_area"] = round(fragment_area, 4)
        if fragment_area > MAX_FRAGMENT_AREA:
            suspect.append("fragmented-area")

    margins = [
        mx1 / width, my1 / height,
        (width - mx2) / width, (height - my2) / height,
    ]
    metrics["frame_margin"] = [round(m, 4) for m in margins]
    # A side the box itself is at is the picture cutting the creature, which is
    # tight-edge's business; on the other three a silhouette in the outer strip ran off
    # the painting onto the card border.
    sides = ("left", "top", "right", "bottom")
    inside = [m for m, side in zip(margins, sides) if not tight[side]]
    if inside and min(inside) < FRAME_EDGE_MARGIN:
        suspect.append("outside-frame")

    if previous is not None and previous.shape == on.shape:
        prev = previous > 0
        prev_area = float(prev.sum())
        if prev_area:
            lost = float((prev & ~on).sum()) / prev_area
            metrics["lost_vs_previous"] = round(lost, 4)
            metrics["gained_vs_previous"] = round(float((on & ~prev).sum()) / prev_area, 4)
            if lost > MAX_LOST_SHARE:
                suspect.append("lost-part")

    return metrics, suspect


def read_alpha(path: Path) -> np.ndarray | None:
    if not path.is_file() or not path.stat().st_size:
        return None
    with Image.open(path) as image:
        return np.asarray(image.getchannel("A"))


def read_rgb(path: Path) -> np.ndarray | None:
    if not path.is_file() or not path.stat().st_size:
        return None
    with Image.open(path) as image:
        return np.asarray(image.convert("RGB"))


def print_summary(
    rows: int, suspect_counts: dict[str, int], passed: int, unmeasured: tuple = (),
    spans: dict[str, int] | None = None,
) -> None:
    """One line per check: how many masks it names, and their share of what it read.

    A check whose enabling option was not given says so instead of counting zero, which
    reads like a clean catalog.  A check that was asked for and still found most rows unread
    -- a version with no measured window has no picture to be measured against -- says how many
    rows it did read, because its zero is their absence rather than their innocence.
    """
    spans = spans or {}
    print(f"suspect checks over {rows} rows (pass {passed})")
    for check in SUSPECT_CHECKS:
        if check in unmeasured:
            print(f"  {check:<16} not measured for {rows} rows")
            continue
        count = suspect_counts.get(check, 0)
        span = spans.get(check, rows)
        share = 100.0 * count / span if span else 0.0
        read = "" if span == rows else f"  of {span} read"
        print(f"  {check:<16} {count:>6}  {share:5.1f}%{read}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jsonl", type=Path, required=True)
    parser.add_argument("--masks", type=Path, required=True)
    parser.add_argument("--report", type=Path, required=True)
    parser.add_argument("--pass-list", type=Path, default=None)
    parser.add_argument("--min-coverage", type=float, default=0.005)
    parser.add_argument("--max-coverage", type=float, default=0.55)
    parser.add_argument("--max-bleed", type=float, default=0.35)
    parser.add_argument("--min-fill", type=float, default=0.08)
    parser.add_argument("--max-hole-ratio", type=float, default=0.02)
    parser.add_argument("--max-specks", type=int, default=0)
    parser.add_argument(
        "--placeholders",
        type=Path,
        default=Path(__file__).with_name("out") / "placeholder-artwork-versions.txt",
        help="versions whose leftover scan is a CardTrader placeholder, never a painting",
    )
    parser.add_argument(
        "--report-only",
        action="store_true",
        help="measure and write the report; the --pass-list file is left untouched",
    )
    parser.add_argument(
        "--enforce",
        action="store_true",
        help="a suspect version fails: the pass list holds only masks that fail no check",
    )
    parser.add_argument(
        "--cards",
        type=Path,
        default=None,
        help="leftover scans (the objects dir): enables the colour-cluster check",
    )
    parser.add_argument(
        "--rects",
        type=Path,
        default=None,
        help="picture rectangles JSONL (same file clean-figure-masks.py --rects takes): enables "
             "the text-under-mask and straight-side checks",
    )
    parser.add_argument(
        "--rect-cards",
        type=Path,
        default=None,
        help="leftover card list CSV (ct_id, version, layout): the version of a rect record "
             "that carries none",
    )
    parser.add_argument(
        "--previous-masks",
        type=Path,
        default=None,
        help="served masks of the same version: report what a rebuild lost",
    )
    args = parser.parse_args(argv)
    if not args.report_only and args.pass_list is None:
        parser.error("--pass-list is required unless --report-only")
    if args.enforce and args.report_only:
        parser.error("--enforce needs --pass-list without --report-only")
    if args.rects is not None and not args.rects.is_file():
        parser.error(f"--rects is not a file: {args.rects}")
    if args.rect_cards is not None:
        if args.rects is None:
            parser.error("--rect-cards is the version list of --rects: pass --rects with it")
        if not args.rect_cards.is_file():
            parser.error(f"--rect-cards is not a file: {args.rect_cards}")
    # The gate reads its rows in full before it writes anything, so pointing an output at
    # the grounding file turns the catalog into the report.
    for flag, target in (("--report", args.report), ("--pass-list", args.pass_list)):
        if target is not None and target.resolve() == args.jsonl.resolve():
            parser.error(f"{flag} must differ from --jsonl: refusing to overwrite {target}")

    # CardTrader ships one generic placeholder image for cards it has no scan of.
    # SAM happily segments its logo, so those masks must never reach the CDN.
    placeholders = set()
    if args.placeholders and args.placeholders.is_file():
        placeholders = {
            line.strip()
            for line in args.placeholders.read_text(encoding="utf-8").splitlines()
            if line.strip()
        }
        print(f"placeholder artworks excluded: {len(placeholders)}", flush=True)

    builder = load_builder()
    rows = builder.load_rows(args.jsonl)
    print(f"rows {len(rows)} masks-dir {args.masks}", flush=True)
    rects, rect_summary = (
        builder.picture_rects(
            args.rects, builder.load_cards(args.rect_cards), builder.row_scans(rows)
        )
        if args.rects is not None else ({}, None)
    )
    if rect_summary:
        print(
            f"rects records={rect_summary['records']} usable={rect_summary['usable']} "
            f"windowed={rect_summary['windowed']} by_scan={rect_summary['by_scan']} "
            f"by_agreement={rect_summary['by_agreement']} "
            f"not_clipped={rect_summary['not_clipped']} "
            f"without_version={rect_summary['no_version']}", flush=True,
        )

    args.report.parent.mkdir(parents=True, exist_ok=True)
    passed: list[str] = []
    fails: dict[str, int] = {}
    suspect_counts: dict[str, int] = {}
    windowed = printed_rows = 0
    with args.report.open("w", encoding="utf-8") as report:
        for row in rows:
            version = builder.safe_version(row["version"])
            path = args.masks / f"{version}.webp"
            verdict = {"version": version, "pass": False}
            if version in placeholders:
                verdict["reasons"] = ["placeholder-scan"]
                verdict["pass"] = False
                fails["placeholder-scan"] = fails.get("placeholder-scan", 0) + 1
                report.write(json.dumps(verdict) + "\n")
                continue
            alpha = None
            try:
                alpha = read_alpha(path)
            except Exception as exc:  # noqa: BLE001 - one unreadable mask fails its row, not the run
                verdict["reasons"] = [f"decode:{type(exc).__name__}"]
            if alpha is None:
                verdict["reasons"] = verdict.get("reasons") or ["missing"]
            else:
                metrics, reasons = {}, []
                try:
                    metrics, reasons = mask_metrics(alpha, row, builder)
                    coverage = metrics.get("coverage", 0.0)
                    if "empty-row-has-alpha" not in reasons:
                        if not (args.min_coverage <= coverage <= args.max_coverage):
                            reasons.append("coverage")
                        if metrics.get("bleed", 0.0) > args.max_bleed:
                            reasons.append("bleed")
                        if metrics.get("fill", 0.0) < args.min_fill:
                            reasons.append("fill")
                        if metrics.get("holes", 0.0) > args.max_hole_ratio:
                            reasons.append("holes")
                        if metrics.get("specks", 0) > args.max_specks:
                            reasons.append("specks")
                except Exception as exc:  # noqa: BLE001 - a mask that will not measure fails the row
                    reasons = [f"decode:{type(exc).__name__}"]
                # Everything below is report-only: a raise here belongs to the new
                # measurements and may not touch the legacy verdict or the pass list.
                suspect: list[str] = []
                parts: dict = {}
                try:
                    rgb = read_rgb(args.cards / str(row.get("image_key") or "")) if args.cards else None
                    previous = (
                        read_alpha(args.previous_masks / f"{version}.webp")
                        if args.previous_masks else None
                    )
                    # A version the run could not place a window on is not measured against one: the
                    # gate says nothing rather than guessing where its card's text starts, and a
                    # version nobody measured cannot fail a check it was never given.
                    entry = rects.get(version)
                    window = (
                        builder.rect_pixels(entry["rect"], alpha.shape[1], alpha.shape[0])
                        if entry else None
                    )
                    if window is not None:
                        windowed += 1
                        printed_rows += bool(entry["full_art"])
                    parts, suspect = part_metrics(
                        alpha, row, rgb=rgb, previous=previous, rect=window,
                        full_art=bool(entry and entry["full_art"]),
                    )
                except Exception as exc:  # noqa: BLE001 - recorded on the row, the mask still scores
                    verdict["parts_error"] = type(exc).__name__
                if args.enforce:
                    reasons = reasons + [s for s in suspect if s not in reasons]
                verdict.update(metrics)
                verdict.update(parts)
                verdict["suspect"] = suspect
                verdict["reasons"] = reasons
            verdict["pass"] = not verdict.get("reasons")
            if verdict["pass"]:
                passed.append(f"{version}.webp")
            else:
                for reason in verdict["reasons"]:
                    fails[reason] = fails.get(reason, 0) + 1
            for check in verdict.get("suspect") or []:
                suspect_counts[check] = suspect_counts.get(check, 0) + 1
            report.write(json.dumps(verdict) + "\n")

    if not args.report_only and args.pass_list is not None:
        args.pass_list.parent.mkdir(parents=True, exist_ok=True)
        args.pass_list.write_text("\n".join(passed) + ("\n" if passed else ""))
    print(f"pass {len(passed)} / {len(rows)}")
    for reason, count in sorted(fails.items(), key=lambda kv: -kv[1]):
        print(f"  fail {reason}: {count}")
    unmeasured = tuple(
        check
        for check, enabled in (
            ("colour-cluster", args.cards is not None),
            ("lost-part", args.previous_masks is not None),
            ("text-under-mask", args.rects is not None),
            ("straight-side", args.rects is not None),
        )
        if not enabled
    )
    # The two picture checks read a version only where a window was placed on it, so their share
    # is of those rows: a report over a set the rectangle file mostly did not name still has to
    # say how little it actually looked at.
    spans = (
        {"text-under-mask": printed_rows, "straight-side": windowed}
        if args.rects is not None else None
    )
    print_summary(len(rows), suspect_counts, len(passed), unmeasured, spans)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
