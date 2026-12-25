#!/usr/bin/env python3
"""Turn reviewed Qwen boxes into silhouette alpha masks with SAM2.

The output is one lossless WebP per CLIP artwork version.  It is transparent
outside the Pokemon silhouettes, so the SPA can scale a masked duplicate of
the card art while leaving the original painting still.  Qwen boxes are only
prompts and never appear in the UI.  ``clean_mask`` fills the interior holes
and drops the speck islands SAM leaves in translucent or holofoil art.

The prompt decisions that keep an attached part of the creature in the
silhouette (``docs/FIGURE_MASKS.md``, "Keeping the whole creature") are off
until asked for: ``--whole-creature`` pads each box, prompts one creature once,
takes the widest candidate SAM is still confident about, and hands that box to
the cleanup.  Without it the prompts, the candidate choice and the cleanup are
what every earlier run used.
"""
from __future__ import annotations

import argparse
import csv
import json
import os
import re
from pathlib import Path
from statistics import median

import numpy as np
from PIL import Image

REPLICA = Path(os.environ.get("POKOIN_NVME_LEFTOVERS", "/home/nez/data/pokoin-leftovers"))
OBJECTS = REPLICA / "objects"
OUT = REPLICA / "figure-masks"
# The grounding JSONL lives on NVMe or in repo scratch, never in /tmp: a run that
# resumes from a tmpfs file can resume from an evicted one.
JSONL = Path(__file__).with_name("out") / "qwen-artwork-figures.jsonl"
MODEL = os.environ.get("POKOIN_SAM2_MODEL", "facebook/sam2.1-hiera-small")

# --- prompt geometry (docs/FIGURE_MASKS.md, "Prompt geometry") ---
# With --whole-creature: pad each box outward by 2% of its own span.  Qwen is asked
# for a *tight* box (qwen-artwork-figures.py PROMPT), and a tight box plus a
# part-preferring selector is how an attached cloud, flame or leaf leaves the silhouette.
BOX_PAD_FRACTION = 0.02
# A small box's 2% is one or two pixels, so the pad never falls below 1.2% of the
# image: ~11 px on a 920-px scan, enough for a wisp tip, far short of the name bar.
BOX_PAD_IMAGE_FRACTION = 0.012
# ...and never passes 15% of the box's own span.  Without that cap the image floor turns
# a 30-px cameo into a 52-px prompt, which is a different subject rather than a margin.
BOX_PAD_SPAN_CAP = 0.15
# Boxes that overlap or sit within 0.8% of the image apart are one creature
# grounded twice (a body and its part); a cameo sits further away and keeps its
# own prompt.
BOX_MERGE_GAP_IMAGE_FRACTION = 0.008
# A wider candidate may not cost much confidence: 0.15 is the slack the clean-art
# builder has always used for the same rule.
CANDIDATE_SLACK = 0.15
# Nine tenths of the prompt is the background inside the box, not the creature: a box over
# a plain sky or an isometric floor gives SAM a confident whole-box candidate.
MAX_BOX_CANDIDATE_SHARE = 0.9
# The two fractions are margins, so a value past a quarter of the card is a typo rather
# than a prompt, and a negative one would silently mean the image floor.
MAX_PROMPT_FRACTION = 0.25
# --- cleanup that keeps attached parts, and only for a run that was given a box ---
# A component this close to the kept body is a part clipped along a thin neck, not
# litter: 0.8% of the scan height, and never under 4 px.
ATTACHED_NEAR_FRACTION = 0.008
ATTACHED_NEAR_MIN_PX = 4
# Foil speckle hugs the silhouette edge, so nearness alone is not a part: an island has to
# be at least this big before closeness keeps it.  The share is what keeps that floor
# meaningful on a 2000-px scan, where 16 px is negligible litter.
ATTACHED_NEAR_MIN_AREA = 16
ATTACHED_NEAR_MIN_SHARE = 0.001
# Inside the creature's own padded prompt box, 1% of the main body is big enough to be
# a leaf, an ear or a flame.  Against the 32 px absolute floor this rescues exactly the
# parts of a small creature, which is where that floor is too blunt; a speck of the same
# size outside the box still dies.  Past a quarter of the body the island is a second
# creature or a patch of background, which is not this rule's business.
ATTACHED_INSIDE_SHARE = 0.01
ATTACHED_INSIDE_MAX_SHARE = 0.25
# A piece of the mask that is neither the body nor reachable from it is not part of the
# creature: it is a loose fragment of the painting, of a rule bar, of background, and the
# hover lifts it into the air beside the Pokémon. 6% of the scan is far enough that a clipped
# tail, ear or flame stays (those sit within the 0.8% above) and far close enough that a
# fragment under the figure, or in a corner of the card, goes.
FAR_FRAGMENT_CARD_FRACTION = 0.06

# --- picture rectangles (docs/FIGURE_MASKS.md, "Printed text under the silhouette") ---
# Full-art cards print their attack and rules text over the painting, so a silhouette cut
# from the scan carries that text with it. The window is measured per card and several cards
# share one CLIP version, and printings are different scans of one painting: the rectangle a
# mask is cut to is the one measured on the card its grounding row is -- that row's ct_id, or
# its scan file, or the card of that name in the leftover list. Only when none of the three
# answers does it fall back to the median of the version's cards, and there the
# agreement has to be loose -- 40 thousandths of the scan, about one printed text line -- since
# two scans of one painting differ by more than two readings of one scan ever does.
RECT_EDGE_SLACK = 40
# The layouts whose text sits on the drawing. CLIP's ``bleed`` is the full-art one; a window
# card paints inside a frame and its text is already outside the silhouette.
FULL_ART_LAYOUTS = frozenset({"bleed"})
RECT_THOUSANDTHS = 1000.0


def safe_version(value: str) -> str:
    version = str(value or "")
    if not re.fullmatch(r"[A-Za-z0-9._-]+", version):
        raise ValueError(f"unsafe version {version!r}")
    return version


def pixel_boxes(figures: list[dict], width: int, height: int) -> list[list[float]]:
    """Map 0..1000 card boxes onto the image's pixels, unpadded.

    A row can carry corners the wrong way round or a box past the card edge, and SAM
    takes an in-picture rectangle or nothing, so every box is ordered and clamped.
    """
    boxes = []
    for figure in figures or []:
        x1, y1, x2, y2 = figure["box"]
        left, right = sorted((x1 * width / 1000, x2 * width / 1000))
        top, bottom = sorted((y1 * height / 1000, y2 * height / 1000))
        edge_x, edge_y = float(width), float(height)
        boxes.append([
            min(max(left, 0.0), edge_x), min(max(top, 0.0), edge_y),
            min(max(right, 0.0), edge_x), min(max(bottom, 0.0), edge_y),
        ])
    return boxes


def pad_boxes(boxes: list[list[float]], width: int, height: int, pad: float) -> list[list[float]]:
    """Grow every box outward by ``pad`` of its own span, clamped to the image.

    ``pad`` of 0 returns the boxes unchanged, which is what a run without
    ``--whole-creature`` (and every caller before it) asks for.  The image fraction is
    the floor that makes the pad mean something on a small box; the span fraction is the
    cap that stops that floor becoming a new box.
    """
    if pad <= 0:
        return [list(box) for box in boxes]
    padded = []
    for x1, y1, x2, y2 in boxes:
        span_x, span_y = x2 - x1, y2 - y1
        grow_x = min(max(pad * span_x, BOX_PAD_IMAGE_FRACTION * width), BOX_PAD_SPAN_CAP * span_x)
        grow_y = min(max(pad * span_y, BOX_PAD_IMAGE_FRACTION * height), BOX_PAD_SPAN_CAP * span_y)
        x1, x2 = x1 - grow_x, x2 + grow_x
        y1, y2 = y1 - grow_y, y2 + grow_y
        # SAM rejects an empty prompt rectangle, so a clamped box stays a box.
        x1, x2 = min(max(x1, 0.0), float(width)), min(max(x2, 0.0), float(width))
        y1, y2 = min(max(y1, 0.0), float(height)), min(max(y2, 0.0), float(height))
        padded.append([x1, y1, max(x2, x1 + 1.0), max(y2, y1 + 1.0)])
    return padded


def prompt_boxes(
    figures: list[dict], width: int, height: int, pad: float, gap: float
) -> list[list[float]]:
    """Every prompt rectangle one row gives SAM, in pixels.

    Each grounded box *plus* each merged creature, so a second animal that shares a box
    with the first still gets a prompt of its own.  ``pad`` and ``gap`` of 0 return the
    grounded boxes exactly as they were, which is every run before ``--whole-creature``.
    """
    boxes = pixel_boxes(figures, width, height)
    together = [box for box in merge_boxes(boxes, width, height, gap) if box not in boxes]
    return pad_boxes(boxes + together, width, height, pad)


def boxes_close(left: list[float], right: list[float], gap: float) -> bool:
    """True when two pixel boxes overlap or sit within ``gap`` of each other."""
    return not (
        left[0] - gap > right[2]
        or right[0] - gap > left[2]
        or left[1] - gap > right[3]
        or right[1] - gap > left[3]
    )


def merge_boxes(boxes: list[list[float]], width: int, height: int, gap_fraction: float) -> list[list[float]]:
    """Union the boxes of one creature into a single prompt rectangle.

    Joining is transitive, so body / cloud / ball grounded as three boxes becomes
    one prompt that holds the whole animal.  ``gap_fraction`` 0 turns merging off
    and returns the boxes exactly as they were grounded.  The gap is a share of the
    longer image side (``pad_boxes`` grows each dimension by its own span).
    """
    if not gap_fraction or not boxes:
        return [list(box) for box in boxes]
    gap = gap_fraction * max(width, height)
    merged = [list(box) for box in boxes]
    while True:
        out: list[list[float]] = []
        changed = False
        for box in merged:
            target = None
            for index, prior in enumerate(out):
                if boxes_close(box, prior, gap):
                    target = index
                    break
            if target is None:
                out.append(list(box))
                continue
            prior = out[target]
            out[target] = [
                min(box[0], prior[0]), min(box[1], prior[1]),
                max(box[2], prior[2]), max(box[3], prior[3]),
            ]
            changed = True
        merged = out
        if not changed:
            return merged


def box_iou(left: list[int], right: list[int]) -> float:
    x1 = max(left[0], right[0])
    y1 = max(left[1], right[1])
    x2 = min(left[2], right[2])
    y2 = min(left[3], right[3])
    intersection = max(0, x2 - x1) * max(0, y2 - y1)
    left_area = (left[2] - left[0]) * (left[3] - left[1])
    right_area = (right[2] - right[0]) * (right[3] - right[1])
    union = left_area + right_area - intersection
    return intersection / union if union else 0.0


def sanitize_figures(figures: list[dict]) -> list[dict]:
    """Remove card-UI thumbnails and duplicate prompts before SAM.

    Evolution-stage thumbnails occupy a small, fixed area above the artwork in
    the upper-left name bar. Qwen occasionally labels those icons as cameos.
    """
    cleaned = []
    for figure in figures or []:
        box = figure.get("box")
        if not isinstance(box, list) or len(box) != 4:
            continue
        x1, y1, x2, y2 = box
        is_evolution_thumbnail = (
            x2 <= 250 and y2 <= 190 and (x2 - x1) <= 200 and (y2 - y1) <= 150
        )
        if is_evolution_thumbnail:
            continue
        if any(box_iou(box, prior["box"]) >= 0.85 for prior in cleaned):
            continue
        cleaned.append(figure)
    return cleaned


def load_rows(path: Path) -> list[dict]:
    rows = {}
    for line in path.read_text().splitlines():
        if not line.strip():
            continue
        row = json.loads(line)
        if not row.get("error"):
            row = dict(row)
            row["figures"] = sanitize_figures(row.get("figures") or [])
            rows[str(row["version"])] = row
    return list(rows.values())


def load_cards(path) -> dict[str, tuple[str, str, str]]:
    """``ct_id -> (version, layout, image)`` from a leftover card list.

    A rectangle is measured on one card and used on a whole CLIP version, so the list is
    what turns a card-numbered measurement into a mask file name. ``image`` is the scan that
    card was read from, and it is the last thing that can say which of a version's measurements
    is the one this silhouette lives in.
    """
    if path is None:
        return {}
    cards: dict[str, tuple[str, str, str]] = {}
    with Path(path).open(newline="", encoding="utf-8") as handle:
        for row in csv.DictReader(handle):
            ct_id = str(row.get("ct_id") or "").strip()
            if ct_id:
                cards[ct_id] = (
                    str(row.get("version") or "").strip(),
                    str(row.get("layout") or "").strip().lower(),
                    str(row.get("image") or "").strip(),
                )
    return cards


def ct_key(value) -> str:
    """A card number as text, which is the only form the two files can be read in.

    A grounding row quotes its ``ct_id`` and a rectangle record writes it a number, and a number
    that came out of a writer as ``112862.0`` is still the one card ``"112862"`` names.
    """
    if isinstance(value, float) and value.is_integer():
        value = int(value)
    return "" if value is None else str(value).strip()


def scan_key(name) -> str:
    """A scan file as a join key: no directory, no extension, no case.

    A rect record names the scan it was measured on the way a file system does, a grounding row
    the way the objects directory does, and the two have to meet on the name alone.
    """
    return Path(str(name or "")).stem.strip().lower()


def row_scans(rows) -> dict[str, dict]:
    """``version -> what its grounding row says about the scan its mask is drawn on``.

    One CLIP version is one painting on many cards, and the leftover scan the grounding job
    prompted from is the frame every mask of that version is registered to. The row names that
    scan two ways -- the card it was read from and the file it is -- because a rectangle record
    carries one of those and a card list the other.
    """
    scans = {}
    for row in rows or []:
        version = str(row.get("version") or "").strip()
        named = {"ct_id": ct_key(row.get("ct_id")), "image_key": str(row.get("image_key") or "").strip()}
        if version and (named["ct_id"] or named["image_key"]):
            scans[version] = named
    return scans


def rect_edges(record: dict) -> list[float] | None:
    """One record's picture rectangle as ``[left, top, right, bottom]`` in thousandths.

    ``None`` for a record that was not measured, or whose numbers do not make a box inside
    the card: an unusable measurement is a card that says nothing, not a rectangle of zero.
    """
    rect = record.get("rect")
    if not record.get("usable") or not isinstance(rect, dict):
        return None
    try:
        left, top = float(rect["x"]), float(rect["y"])
        right, bottom = left + float(rect["w"]), top + float(rect["h"])
    except (KeyError, TypeError, ValueError):
        return None
    edges = (left, top, right, bottom)
    if any(not 0.0 <= value <= RECT_THOUSANDTHS for value in edges):
        return None
    if right <= left or bottom <= top:
        return None
    return [float(value) for value in edges]


def whole_card_rects(path) -> list[str]:
    """The ``ct_id``s whose measured window is the card itself.

    A scanner that found no frame at all returns the whole card, and a silhouette cut to that is
    not cut: it keeps the name bar, the attack rows and the fades of its own head and feet.  A record whose
    numbers do not make a box says nothing, so it is not here -- only a measurement that answers
    with the whole of the card.
    """
    at_fault = []
    for line in Path(path).read_text(encoding="utf-8").splitlines():
        if not line.strip():
            continue
        record = json.loads(line)
        edges = rect_edges(record)
        if edges and edges[0] == edges[1] == 0.0 and edges[2:] == [RECT_THOUSANDTHS] * 2:
            at_fault.append(ct_key(record.get("ct_id")) or "?")
    return at_fault


def picture_rects(path, cards=None, scans=None) -> tuple[dict[str, dict], dict[str, int]]:
    """Each version's picture rectangle, and what reading the file said.

    ``path`` is one JSON record per line -- ``ct_id`` (a number or a string, both are read),
    ``version`` (a card list can supply it), ``layout``, ``usable``, ``rect``, and ``scan_file``,
    the scan the rectangle was measured on, however the writer spelled it. ``scans`` is
    ``row_scans`` of the grounding rows: a silhouette lives in the frame of one scan, so the
    measurement of *that* card is the rectangle it is cut to, whatever the version's other
    printings measured. A row reaches its record three ways and the first that answers wins --
    the card number, then the scan file name, then the card list, which is what says a file of
    this version belongs to which card. Only a version no row places falls back to the median of
    its cards, and only while every edge of theirs agrees within ``RECT_EDGE_SLACK`` -- the median
    of two answers that far apart is a window neither card has.
    Answers ``(version -> {"rect", "full_art"}, summary)``; a version that is absent, or present
    with ``usable`` false, or whose cards disagree, is a mask that is written whole and counted in
    ``not_clipped``, and the versions that got a window at all are counted in ``windowed``.
    """
    summary = {
        "records": 0, "usable": 0, "windowed": 0, "by_scan": 0, "by_agreement": 0,
        "not_clipped": 0, "no_version": 0,
    }
    if path is None:
        return {}, summary
    known = cards if isinstance(cards, dict) else load_cards(cards)
    own = scans or {}
    # Which card of a version *is* a given scan file, read off the list once: a measurement whose
    # own path is missing is still the measurement of the card the row's file belongs to.
    listed: dict[tuple[str, str], str] = {}
    for ct_id, (card_version, _, image) in known.items():
        stem = scan_key(image)
        if card_version and stem:
            listed.setdefault((card_version, stem), ct_id)
    groups: dict[str, list[tuple[list[float], bool, str, str]]] = {}
    for line in Path(path).read_text(encoding="utf-8").splitlines():
        if not line.strip():
            continue
        record = json.loads(line)
        summary["records"] += 1
        edges = rect_edges(record)
        if edges is None:
            continue
        ct_id = ct_key(record.get("ct_id"))
        listed_version, listed_layout = (known.get(ct_id) or ("", "", ""))[:2]
        version = str(record.get("version") or "").strip() or listed_version
        layout = str(record.get("layout") or "").strip().lower() or listed_layout
        if not version:
            summary["no_version"] += 1
            continue
        summary["usable"] += 1
        groups.setdefault(version, []).append(
            (edges, layout in FULL_ART_LAYOUTS, ct_id, scan_key(record.get("scan_file")))
        )
    rects: dict[str, dict] = {}
    for version, records in groups.items():
        row = own.get(version) or {}
        card, image = str(row.get("ct_id") or ""), scan_key(row.get("image_key"))
        measured = next((item for item in records if card and item[2] == card), None)
        if measured is None and image:
            measured = next((item for item in records if item[3] == image), None)
        if measured is None and image:
            # The card list is the only file that says which card of this version that scan is, and
            # a record that lost its own path is still the record of that card.
            of_image = listed.get((version, image), "")
            measured = next((item for item in records if of_image and item[2] == of_image), None)
        if measured is not None:
            rects[version] = {"rect": list(measured[0]), "full_art": measured[1]}
            summary["by_scan"] += 1
            continue
        edges = [edge for edge, _, _, _ in records]
        if any(
            max(edge[i] for edge in edges) - min(edge[i] for edge in edges) > RECT_EDGE_SLACK
            for i in range(4)
        ):
            summary["not_clipped"] += 1
            continue
        summary["by_agreement"] += 1
        rects[version] = {
            "rect": [float(median([edge[i] for edge in edges])) for i in range(4)],
            "full_art": any(full_art for _, full_art, _, _ in records),
        }
    summary["windowed"] = len(rects)
    return rects, summary


def rect_pixels(rect: list[float], width: int, height: int) -> list[int]:
    """A picture rectangle of thousandths, in the mask's pixels, ordered and clamped.

    The cut runs on the half-open range ``[left, right)``, so a rectangle squeezed by the
    clamp still keeps one row and one column: an empty one is a silhouette erased.
    """
    x1, x2 = sorted((rect[0], rect[2]))
    y1, y2 = sorted((rect[1], rect[3]))

    def edge(value: float, span: int) -> int:
        return int(round(min(max(value, 0.0), RECT_THOUSANDTHS) * span / RECT_THOUSANDTHS))

    lo_x = min(edge(x1, width), width - 1)
    lo_y = min(edge(y1, height), height - 1)
    hi_x = min(max(edge(x2, width), lo_x + 1), width)
    hi_y = min(max(edge(y2, height), lo_y + 1), height)
    return [lo_x, lo_y, hi_x, hi_y]


def choose_confident_candidate(
    scores: list[float], areas: list[int], slack: float, box_area: float | None = None
) -> int:
    """The widest candidate within ``slack`` of the best score that is not the box.

    SAM's three candidates are roughly sub-part / part / whole. On the clean painting the
    best-scored one is often a part (Honchkrow's wing, half of Electrode), so prefer the
    widest candidate SAM is still confident about -- unless it covers the prompt itself,
    which is the background inside the box and lifts nothing but sky.  An equal area
    falls to the earlier candidate, as ``max`` over an ordered range has always done, and
    so does a box none of the candidates left, where width is all the signal there is.
    """
    limit = max(scores) - slack
    ranked = sorted(
        (k for k, score in enumerate(scores) if score >= limit),
        key=lambda k: areas[k],
        reverse=True,
    )
    if box_area:
        roomy = [k for k in ranked if areas[k] < MAX_BOX_CANDIDATE_SHARE * box_area]
        if roomy:
            return roomy[0]
    return ranked[0]


def candidate_slices(masks, scores):
    """Bring a SAM response to ``(boxes, candidates, h, w)`` tensors on the CPU."""
    masks = masks.detach().cpu()
    scores = scores.detach().cpu()
    while masks.ndim > 4:
        masks = masks[0]
    while scores.ndim > 2:
        scores = scores[0]
    if masks.ndim == 3:
        masks = masks.unsqueeze(0)
    if scores.ndim == 1:
        scores = scores.unsqueeze(0)
    return masks, scores


def union_best_masks(masks, scores) -> np.ndarray:
    """Pick SAM's best candidate for each Qwen box and union the silhouettes."""
    import torch

    masks, scores = candidate_slices(masks, scores)
    union = torch.zeros(masks.shape[-2:], dtype=torch.bool)
    for index in range(masks.shape[0]):
        candidate = int(torch.argmax(scores[min(index, scores.shape[0] - 1)]))
        union |= masks[index, candidate] > 0
    return union.numpy()


def union_largest_masks(
    masks, scores, slack: float, box_areas: list[float] | None = None
) -> np.ndarray:
    """Per box, the largest SAM candidate scoring within ``slack`` of the best."""
    import torch

    masks, scores = candidate_slices(masks, scores)
    union = torch.zeros(masks.shape[-2:], dtype=torch.bool)
    for index in range(masks.shape[0]):
        row = scores[min(index, scores.shape[0] - 1)]
        areas = [int((masks[index, k] > 0).sum()) for k in range(masks.shape[1])]
        box_area = box_areas[min(index, len(box_areas) - 1)] if box_areas else None
        pick = choose_confident_candidate([float(v) for v in row], areas, slack, box_area)
        union |= masks[index, pick] > 0
    return union.numpy()


def clean_mask(
    mask: np.ndarray,
    max_hole_frac: float = 0.05,
    min_island_px: int = 32,
    min_island_frac: float = 0.002,
    keep_boxes: list[list[float]] | None = None,
) -> np.ndarray:
    """Fill interior lakes and drop speck islands from a SAM silhouette.

    SAM follows the painted background through translucent bodies (Lampent
    glass) and holofoil texture, so the union comes back with interior holes
    and hundreds of detached islands that the album hover renders as empty
    spots and granular glitch specks.  Fill background components that do not
    touch the border when they are small next to the silhouette, keep islands
    that could be a real second figure, and settle the edge with one binary
    closing.  Legitimately open silhouettes keep gaps larger than
    ``max_hole_frac`` of the mask area.

    With ``keep_boxes`` -- the prompt rectangles the silhouette was cut from -- an
    island under the area floor is dropped only when it is neither near the kept body
    nor a part-sized piece inside the box that holds it, so a clipped cloud, flame or
    leaf survives while foil speckle still dies.  Without them the islands are judged on
    size alone, exactly as before that option existed.

    With those boxes an island *over* the floor is judged by the same reach: a piece that
    starts ``FAR_FRAGMENT_CARD_FRACTION`` of the scan away from the largest body and sits
    outside every prompt box is a loose fragment, whatever its size, and it goes.  A run
    without boxes keeps judging big islands on size alone, so a second grounded animal of a
    Tag Team painting still lifts with the first.
    """
    from scipy import ndimage

    on = mask.astype(bool)
    if not on.any():
        return on

    structure = np.ones((3, 3), dtype=int)
    # Pad before closing: scipy erodes with border_value=0, which would eat
    # silhouettes that touch the image edge.  Closing must only ever add.
    padded = np.pad(on, 2)
    on = ndimage.binary_closing(padded, structure=structure)[2:-2, 2:-2]

    labels, count = ndimage.label(on, structure=structure)
    if count > 1:
        sizes = np.bincount(labels.ravel())
        largest = int(sizes[1:].max())
        largest_label = int(np.argmax(sizes[1:])) + 1
        near = max(ATTACHED_NEAR_MIN_PX, round(ATTACHED_NEAR_FRACTION * on.shape[0]))
        boxes = [[int(round(v)) for v in box] for box in keep_boxes or []]
        keep = sizes >= max(min_island_px, min_island_frac * largest)
        keep[0] = False
        dropped = [label for label in range(1, count + 1) if not keep[label]]
        if boxes:
            # One distance map from everything the area rule already kept (the main body
            # among it), read once per candidate island, and one from the largest body alone,
            # which is what decides whether a kept island is a part or a loose fragment.
            free = ndimage.distance_transform_edt(~keep[labels])
            to_body = ndimage.distance_transform_edt(labels != largest_label)
            regions = ndimage.find_objects(labels)
            floor = max(ATTACHED_NEAR_MIN_AREA, ATTACHED_NEAR_MIN_SHARE * largest)
            far = FAR_FRAGMENT_CARD_FRACTION * on.shape[0]
            for label in dropped:
                region = regions[label - 1]
                if region is None:
                    continue
                inside = labels[region] == label
                top, left = region[0].start, region[1].start
                size = int(sizes[label])
                attached = size >= floor and bool((free[region][inside] <= near).any())
                held = _held_by_box(boxes, inside, (top, left), near, size, largest)
                if attached or held:
                    keep[label] = True
            for label in range(1, count + 1):
                if label == largest_label or not keep[label]:
                    continue
                region = regions[label - 1]
                if region is None:
                    continue
                inside = labels[region] == label
                if to_body[region][inside].min() <= far:
                    continue
                # Big enough to have survived on its own and too far to be a limb of the
                # creature: it stays only when a prompt box asked for it, which is how a
                # second animal of a Tag Team painting, or the cloud riding the balloon, is
                # kept while a fragment of the rules bar is not.
                if not _inside_any_box(boxes, inside, (region[0].start, region[1].start), near):
                    keep[label] = False
        on = keep[labels]

    on_area = int(on.sum())
    if on_area:
        filled = ndimage.binary_fill_holes(on)
        holes = filled & ~on
        hole_labels, hole_count = ndimage.label(holes, structure=structure)
        if hole_count:
            hole_sizes = np.bincount(hole_labels.ravel())
            drop = hole_sizes > max_hole_frac * on_area
            drop[0] = True
            on = on | (holes & ~drop[hole_labels])
    return on


def _inside_box(component: np.ndarray, origin: tuple[int, int], box: list[int], slack: int) -> bool:
    """True when the component sits inside ``box`` grown by ``slack`` pixels."""
    rows = np.flatnonzero(component.any(axis=1))
    cols = np.flatnonzero(component.any(axis=0))
    if not rows.size or not cols.size:
        return False
    x1, y1, x2, y2 = box
    top, left = origin
    return (
        rows[0] + top >= y1 - slack
        and cols[0] + left >= x1 - slack
        and rows[-1] + top <= y2 + slack
        and cols[-1] + left <= x2 + slack
    )


def _inside_any_box(
    boxes: list[list[int]], component: np.ndarray, origin: tuple[int, int], slack: int
) -> bool:
    """True when one prompt box, grown by ``slack``, holds the whole component.

    The box that contains the island, never the union of every box on the card: a union
    over a creature and a corner cameo spans the illustration, and a fragment anywhere in it
    is not the first creature's part.
    """
    return any(_inside_box(component, origin, box, slack) for box in boxes)


def _held_by_box(
    boxes: list[list[int]],
    component: np.ndarray,
    origin: tuple[int, int],
    slack: int,
    size: int,
    largest: int,
) -> bool:
    """True when one prompt box holds an island the size of a part of that body."""
    if not ATTACHED_INSIDE_SHARE * largest <= size <= ATTACHED_INSIDE_MAX_SHARE * largest:
        return False
    return _inside_any_box(boxes, component, origin, slack)


def mask_alpha(mask: np.ndarray) -> np.ndarray:
    """A boolean silhouette as the 0..255 alpha a WebP carries."""
    return mask.astype(bool).astype(np.uint8) * 255


def write_alpha(alpha: np.ndarray, path: Path) -> None:
    """Write 8-bit alpha, so a softened cut keeps its ramp instead of a hard line."""
    image = Image.fromarray(np.asarray(alpha, dtype=np.uint8), mode="L")
    rgba = Image.new("RGBA", image.size, (255, 255, 255, 0))
    rgba.putalpha(image)
    tmp = path.with_suffix(path.suffix + ".tmp")
    rgba.save(tmp, format="WEBP", lossless=True, method=6)
    tmp.replace(path)


def write_mask(mask: np.ndarray, path: Path) -> None:
    write_alpha(mask_alpha(mask), path)


def resolve_dirs(source: Path, out: Path, source_flag: str = "--objects") -> tuple[Path, Path]:
    """Refuse a run whose output directory is the directory it reads.

    Every builder here skips a non-empty destination, so rebuilding into the
    source directory is a silent no-op that reports itself as finished.
    """
    if source.resolve() == out.resolve():
        raise SystemExit(f"--out must differ from {source_flag}: refusing to rebuild into {out}")
    return source, out


# (option, value with --whole-creature, value without it)
PROMPT_DEFAULTS = (
    ("box_pad", BOX_PAD_FRACTION, 0.0),
    ("merge_gap", BOX_MERGE_GAP_IMAGE_FRACTION, 0.0),
    ("select", "largest", "best"),
)


def add_prompt_options(parser: argparse.ArgumentParser, select: bool = False) -> None:
    """The prompt options every mask job here shares, defaulted to what runs today."""
    parser.add_argument(
        "--box-pad",
        type=float,
        default=None,
        help=f"grow each prompt box by this fraction of its own span "
             f"(default 0, or {BOX_PAD_FRACTION} with --whole-creature)",
    )
    parser.add_argument(
        "--merge-gap",
        type=float,
        default=None,
        help=f"prompt one creature once: merge boxes within this fraction of the image apart "
             f"(default 0, or {BOX_MERGE_GAP_IMAGE_FRACTION} with --whole-creature)",
    )
    parser.add_argument(
        "--whole-creature",
        action="store_true",
        help="pad every prompt box, merge the boxes of one creature, and let the cleanup keep "
             "the parts inside them: the geometry that holds a cloud, flame or leaf on",
    )
    if select:
        parser.add_argument(
            "--select",
            choices=["best", "largest"],
            default=None,
            help="best: SAM's top-scored candidate per box (what runs today); "
                 "largest: the widest candidate within --slack",
        )


def resolve_prompt_options(
    parser: argparse.ArgumentParser, args: argparse.Namespace
) -> argparse.Namespace:
    """Default the prompt options, reject the values that mean something else, hand them back."""
    for name, on, off in PROMPT_DEFAULTS:
        if getattr(args, name, None) is None:
            setattr(args, name, on if args.whole_creature else off)
    for name in ("box_pad", "merge_gap"):
        value = getattr(args, name, None)
        if value is not None and not 0.0 <= value <= MAX_PROMPT_FRACTION:
            parser.error(f"--{name.replace('_', '-')} must be within 0..{MAX_PROMPT_FRACTION}")
    return args


def prompt_geometry_wanted(args: argparse.Namespace) -> bool:
    """Whether the run asked for the whole-creature geometry, by flag or by any part.

    A single explicit ``--box-pad`` counts: the cleanup reads the same boxes, and a padded
    prompt with the boxless cleanup would keep the part SAM found and then drop it.
    """
    return bool(
        args.whole_creature
        or getattr(args, "box_pad", 0.0)
        or getattr(args, "merge_gap", 0.0)
        or getattr(args, "select", None) == "largest"
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jsonl", type=Path, default=JSONL)
    parser.add_argument("--objects", type=Path, default=OBJECTS)
    parser.add_argument("--out", type=Path, default=OUT)
    parser.add_argument("--limit", type=int, default=0)
    parser.add_argument(
        "--no-clean",
        action="store_true",
        help="write the raw SAM union without hole/island cleanup",
    )
    add_prompt_options(parser, select=True)
    parser.add_argument("--slack", type=float, default=CANDIDATE_SLACK)
    args = parser.parse_args(argv)
    resolve_prompt_options(parser, args)
    args.objects, args.out = resolve_dirs(args.objects, args.out)

    rows = load_rows(args.jsonl)
    if args.limit:
        rows = rows[: max(0, args.limit)]
    args.out.mkdir(parents=True, exist_ok=True)

    import torch
    from transformers import Sam2Model, Sam2Processor

    device = "cuda" if torch.cuda.is_available() else "cpu"
    processor = Sam2Processor.from_pretrained(MODEL)
    model = Sam2Model.from_pretrained(MODEL).to(device).eval()
    print(f"rows {len(rows)} model={MODEL} device={device}", flush=True)

    with torch.inference_mode():
        for index, row in enumerate(rows, start=1):
            version = safe_version(row["version"])
            dest = args.out / f"{version}.webp"
            if dest.is_file() and dest.stat().st_size:
                continue
            source = args.objects / row["image_key"]
            with Image.open(source) as image:
                rgb = image.convert("RGB")
            figures = row.get("figures") or []
            if prompt_geometry_wanted(args):
                # Merge on the grounded geometry, then pad: the pad must not be what
                # makes two separate creatures share one prompt.
                boxes = prompt_boxes(
                    figures, rgb.width, rgb.height, args.box_pad, args.merge_gap
                )
                keep_boxes = boxes
            else:
                boxes = pixel_boxes(figures, rgb.width, rgb.height)
                keep_boxes = None
            if not boxes:
                write_mask(np.zeros((rgb.height, rgb.width), dtype=bool), dest)
                continue
            inputs = processor(images=rgb, input_boxes=[boxes], return_tensors="pt")
            inputs = {key: value.to(device) if hasattr(value, "to") else value for key, value in inputs.items()}
            outputs = model(**inputs, multimask_output=True)
            masks = processor.post_process_masks(
                outputs.pred_masks.cpu(), inputs["original_sizes"].cpu()
            )[0]
            if args.select == "largest":
                areas = [(box[2] - box[0]) * (box[3] - box[1]) for box in boxes]
                union = union_largest_masks(masks, outputs.iou_scores, args.slack, areas)
            else:
                union = union_best_masks(masks, outputs.iou_scores)
            write_mask(union if args.no_clean else clean_mask(union, keep_boxes=keep_boxes), dest)
            print(f"{index}/{len(rows)} {version} figures={len(figures)} prompts={len(boxes)}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
