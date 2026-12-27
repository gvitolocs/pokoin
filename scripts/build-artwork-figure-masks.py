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

A silhouette a person had to fix is data rather than a hand-composed file: a row
of ``scripts/data/figure-mask-overrides.jsonl`` replaces the grounding row of its
version and can name the scan to build from, the checkpoint to prompt, the
candidate rule, and the parts that were placed by hand (``docs/FIGURE_MASKS.md``,
"Reviewed overrides").  ``--no-overrides`` ignores that file, ``--only-overrides``
builds nothing else, and ``--sharpest-scan`` picks, for a grounding row whose
version has several printings, the printing whose scan holds the most pixels.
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
# The reviewed rows live in the repository, because they are the review: which scan a silhouette
# was cut from, which checkpoint was prompted, and which part no model could be made to follow.
OVERRIDES = Path(__file__).with_name("data") / "figure-mask-overrides.jsonl"
# A row names a checkpoint by its short side.  The default stays whatever the environment says, so
# a run that asks for neither keeps building exactly what it built before.
SAM_MODELS = {"small": "facebook/sam2.1-hiera-small", "large": "facebook/sam2.1-hiera-large"}
OVERRIDE_KEYS = frozenset({
    "version", "name", "note", "scan_file", "sam_model", "select",
    "coordinate_space", "figures", "shapes", "exclude", "clean",
})
OVERRIDE_SELECTS = frozenset({"best", "largest"})
# Every number of a reviewed row is thousandths of the card it was read on, the way a grounding
# row's boxes are; a row that spells the space another way is a row nobody checked.
COORDINATE_SPACES = frozenset({"full_card_1000"})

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


def coordinate_number(value, line: int, what: str) -> float:
    """One number a reviewed row carries, or the reason that row is not buildable."""
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ValueError(f"line {line}: {what} must be a number")
    return float(value)


def card_number(value, line: int, what: str) -> float:
    """One coordinate of a reviewed row, in 0..1000, or the reason the row is not buildable."""
    number = coordinate_number(value, line, what)
    if not 0.0 <= number <= RECT_THOUSANDTHS:
        raise ValueError(f"line {line}: {what} outside 0..{int(RECT_THOUSANDTHS)}")
    return number


def span_numbers(values, count: int, line: int, what: str) -> list[float]:
    """The numbers a box, an ellipse or a fade has to carry, read as numbers and not yet as places."""
    if not isinstance(values, list) or len(values) != count:
        raise ValueError(f"line {line}: {what} must be {count} numbers of the card")
    return [coordinate_number(value, line, f"{what} number") for value in values]


def card_span(values, count: int, line: int, what: str) -> list[float]:
    """A box, an ellipse or a fade: the numbers it has to carry, every one of them on the card."""
    numbers = span_numbers(values, count, line, what)
    return [card_number(number, line, f"{what} number") for number in numbers]


def override_ellipse(values, line: int) -> list[float]:
    """An ellipse, judged by its own rule first: a radius is a size, the other numbers are places.

    ``rx`` of zero is the mistake of writing a shape's width instead of its half-width, and a
    negative one the mistake of writing two corners instead of a centre. Both are refused as the
    radius they are, because a card-range message would send the reader to the centre.
    """
    numbers = span_numbers(values, 4, line, "an ellipse")
    if numbers[2] <= 0.0 or numbers[3] <= 0.0:
        raise ValueError(f"line {line}: an ellipse rx and ry must be positive")
    return [card_number(number, line, "an ellipse number") for number in numbers]


def override_figures(values, line: int) -> list[dict]:
    """The prompt boxes of a reviewed row, written the way a grounding row writes them."""
    if not isinstance(values, list):
        raise ValueError(f"line {line}: figures must be a list")
    figures = []
    for figure in values:
        if not isinstance(figure, dict) or set(figure) - {"label", "box"}:
            raise ValueError(f"line {line}: a figure is a label and a box")
        figures.append({
            "label": str(figure.get("label") or ""),
            "box": card_span(figure.get("box"), 4, line, "a figure box"),
        })
    return figures


def override_shapes(values, line: int) -> list[dict]:
    """The parts of a reviewed row that were placed by hand: an ellipse, and how it fades in."""
    if not isinstance(values, list):
        raise ValueError(f"line {line}: shapes must be a list")
    shapes = []
    for shape in values:
        if not isinstance(shape, dict) or set(shape) - {"ellipse", "fade_top"}:
            raise ValueError(f"line {line}: a shape is an ellipse and an optional fade")
        ellipse = override_ellipse(shape.get("ellipse"), line)
        fade = shape.get("fade_top")
        if fade is not None:
            fade = card_span(fade, 2, line, "a fade")
            if fade[0] >= fade[1]:
                raise ValueError(f"line {line}: a fade needs its first y below its second")
        shapes.append({"ellipse": ellipse, "fade_top": fade})
    return shapes


def override_excludes(values, line: int) -> list[list[float]]:
    """The boxes a reviewed row empties after everything else is drawn."""
    if not isinstance(values, list):
        raise ValueError(f"line {line}: exclude must be a list of boxes")
    return [card_span(box, 4, line, "an excluded box") for box in values]


def parse_override(row, line: int) -> dict:
    """One reviewed row, checked and filled in with the defaults the builder needs.

    Every refusal says which line it came from and what is wrong, because the file is read whole
    before a checkpoint loads and the person fixing it should not have to run the build twice per
    typo.
    """
    if not isinstance(row, dict):
        raise ValueError(f"line {line}: not a JSON object")
    if "image_key" in row:
        # A row copied from a grounding row names the same thing the other way, and only a refusal
        # that says both names saves the reader from hunting for it.
        raise ValueError(f"line {line}: the overrides file names its scan scan_file, not image_key")
    unknown = sorted(set(row) - OVERRIDE_KEYS)
    if unknown:
        raise ValueError(f"line {line}: unknown key {unknown[0]!r}")
    version = str(row.get("version") or "").strip()
    if not version:
        raise ValueError(f"line {line}: missing version")
    try:
        safe_version(version)
    except ValueError as error:
        raise ValueError(f"line {line}: {error}") from None
    for key in ("scan_file", "note"):
        if not str(row.get(key) or "").strip():
            raise ValueError(f"line {line}: missing {key}")
    model = row.get("sam_model")
    if model is not None and model not in SAM_MODELS:
        raise ValueError(f"line {line}: sam_model must be small or large")
    select = row.get("select")
    if select is not None and select not in OVERRIDE_SELECTS:
        raise ValueError(f"line {line}: select must be best or largest")
    space = row.get("coordinate_space")
    if space is not None and space not in COORDINATE_SPACES:
        raise ValueError(f"line {line}: coordinate_space must be full_card_1000")
    clean = row.get("clean")
    if clean is not None and not isinstance(clean, bool):
        raise ValueError(f"line {line}: clean must be true or false")
    figures = override_figures(row.get("figures") or [], line)
    shapes = override_shapes(row.get("shapes") or [], line)
    if not figures and not shapes:
        raise ValueError(f"line {line}: neither figures nor shapes")
    return {
        "version": version,
        "name": str(row.get("name") or "").strip(),
        "note": str(row["note"]).strip(),
        "scan_file": str(row["scan_file"]).strip(),
        "sam_model": model,
        "select": select,
        "clean": clean,
        "figures": figures,
        "shapes": shapes,
        "exclude": override_excludes(row.get("exclude") or [], line),
    }


def load_overrides(path) -> dict[str, dict]:
    """Each reviewed row by version, in the order the file writes them.

    Nothing here is forgiving on purpose: a row that cannot be read stops the run, so a silhouette
    is never written from a half-understood instruction.  A file that is not there is not a broken
    row, it is a project with no reviews yet.
    """
    if path is None:
        return {}
    path = Path(path)
    if not path.is_file():
        return {}
    overrides: dict[str, dict] = {}
    for line, text in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1):
        if not text.strip():
            continue
        try:
            row = json.loads(text)
        except json.JSONDecodeError as error:
            raise SystemExit(f"overrides {path}: line {line}: not JSON ({error.msg})") from None
        try:
            override = parse_override(row, line)
        except ValueError as error:
            raise SystemExit(f"overrides {path}: {error}") from None
        version = override["version"]
        if version in overrides:
            raise SystemExit(f"overrides {path}: line {line}: version {version} twice")
        overrides[version] = override
    return overrides


def model_for(override: dict) -> str:
    """The checkpoint a reviewed row is prompted with, which is the run's default by silence."""
    return SAM_MODELS[override["sam_model"]] if override["sam_model"] else MODEL


def build_jobs(rows, overrides: dict[str, dict], only_overrides: bool = False) -> list[dict]:
    """What this run builds, in order, each entry saying which row it builds from.

    A reviewed row takes the place its grounding row had, so the run still reads top to bottom the
    way it always did; a reviewed version no grounding row carries is built after them.  With
    ``--only-overrides`` the grounding rows are not built at all.
    """
    if only_overrides:
        return [
            {"version": version, "override": override, "row": None}
            for version, override in overrides.items()
        ]
    jobs, grounded = [], set()
    for row in rows:
        version = str(row.get("version") or "")
        grounded.add(version)
        override = overrides.get(version)
        jobs.append({"version": version, "override": override, "row": None if override else row})
    for version, override in overrides.items():
        if version not in grounded:
            jobs.append({"version": version, "override": override, "row": None})
    return jobs


def grounding_rows(path: Path, only_overrides: bool) -> list[dict]:
    """The rows a run grounds its silhouettes on, which a run of reviews alone does not need.

    ``scripts/qwen-artwork-figures.py`` writes this file, so a fresh checkout has none of it, and a
    reviewed version needs nothing from it: the row brings its own scan, boxes and checkpoint.  Any
    other run has nothing to build without it, and one line naming the path and the step that writes
    it says more than a traceback over a file that was never produced.
    """
    if not Path(path).is_file():
        if only_overrides:
            print(f"no grounding file at {path}: building the reviewed rows alone", flush=True)
            return []
        raise SystemExit(f"--jsonl {path} is not there: scripts/qwen-artwork-figures.py writes it")
    return load_rows(path)


def version_scans(path) -> dict[str, list[str]]:
    """``version -> the scans the card list gives it``, which is what a sharper printing is picked from.

    The list is a convenience for a trial rather than a source of truth, so a file that is missing,
    unreadable or empty is a run that keeps each row's own scan instead of an error.
    """
    if path is None or not Path(path).is_file():
        return {}
    try:
        cards = load_cards(path)
    except OSError:
        return {}
    scans: dict[str, list[str]] = {}
    for version, _, image in cards.values():
        if version and image:
            scans.setdefault(version, []).append(image)
    return scans


def scan_pixels(path: Path) -> int:
    """How many pixels a scan holds, or 0 when there is no whole file there to ask."""
    try:
        with Image.open(path) as image:
            return int(image.width) * int(image.height)
    except (OSError, ValueError):
        return 0


def sharpest_scan(objects: Path, own: str, images: list[str]) -> str:
    """The printing of one version whose scan holds the most pixels.

    A box is thousandths of the card, so the grounding row's prompt lands in the same place of a
    sharper scan of the same painting, and a sharper scan is the one SAM can follow an edge along.
    Equal sizes keep the row's own scan -- nothing was gained by moving -- and a scan that is not
    there, or cannot be read, is not a candidate.
    """
    best, best_pixels = own, scan_pixels(objects / own) if own else 0
    for image in images or []:
        if not image or image == own:
            continue
        pixels = scan_pixels(objects / image)
        if pixels > best_pixels:
            best, best_pixels = image, pixels
    return best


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


def fade_ramp(fade_top: list[float], height: int) -> np.ndarray:
    """What share of itself each row of a fading shape keeps: nothing at ``y0``, all of it at ``y1``.

    A part that reaches under the printed name line has to lift into it rather than start on a hard
    row, and the ramp is measured in thousandths of the card so a small scan fades over the same
    stretch of painting a large one does.
    """
    y0, y1 = fade_top
    rows = np.arange(height, dtype=float) * RECT_THOUSANDTHS / height
    return np.clip((rows - y0) / (y1 - y0), 0.0, 1.0)


def shape_alpha(shape: dict, width: int, height: int) -> np.ndarray:
    """One hand-placed shape as the 0..255 alpha it adds to a silhouette.

    Each axis is scaled by its own size: a card is not square, so an ellipse given as 300 by 212
    thousandths is as wide on the card as it is tall, not as wide on a square crop of it.
    """
    centre_x, centre_y, span_x, span_y = shape["ellipse"]
    centre_x, span_x = centre_x * width / RECT_THOUSANDTHS, span_x * width / RECT_THOUSANDTHS
    centre_y, span_y = centre_y * height / RECT_THOUSANDTHS, span_y * height / RECT_THOUSANDTHS
    across = (np.arange(width, dtype=float) - centre_x) / span_x
    down = (np.arange(height, dtype=float) - centre_y) / span_y
    inside = (down * down)[:, None] + (across * across)[None, :] <= 1.0
    alpha = np.rint(inside * 255.0).astype(np.uint8)
    fade = shape.get("fade_top")
    if fade is not None:
        alpha = np.rint(alpha * fade_ramp(fade, height)[:, None]).astype(np.uint8)
    return alpha


def apply_excludes(alpha: np.ndarray, boxes: list[list[float]], width: int, height: int) -> np.ndarray:
    """Empty the alpha inside each box, and touch no row outside one."""
    for x1, y1, x2, y2 in pixel_boxes([{"box": box} for box in boxes], width, height):
        left, top = int(round(x1)), int(round(y1))
        right, bottom = int(round(x2)), int(round(y2))
        alpha[top:bottom + 1, left:right + 1] = 0
    return alpha


def reviewed_alpha(
    union: np.ndarray | None,
    override: dict,
    width: int,
    height: int,
    clean: bool,
    keep_boxes: list[list[float]] | None = None,
) -> np.ndarray:
    """The alpha a reviewed row writes: SAM's part, the shapes joined onto it, the boxes emptied.

    The order is the whole point of the row.  The cleanup runs on the SAM part alone, so a shape is
    never counted as a speck the way a foil island is, and never filled as a lake the way a painted
    gap is; the exclusions run last, so a box that names printed text takes the hand-placed part
    with it.  A row with no boxes and only shapes is a silhouette made of nothing else.
    """
    part = clean_mask(union, keep_boxes=keep_boxes) if (clean and union is not None) else union
    alpha = mask_alpha(part) if part is not None else np.zeros((height, width), dtype=np.uint8)
    for shape in override["shapes"]:
        alpha = np.maximum(alpha, shape_alpha(shape, width, height))
    return apply_excludes(alpha, override["exclude"], width, height)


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


def pick_device() -> str:
    """Where a checkpoint runs: the accelerator torch can see, otherwise the CPU."""
    import torch

    return "cuda" if torch.cuda.is_available() else "cpu"


def load_segmenter(model: str):
    """One SAM 2.1 checkpoint, read once per run and kept for the rows that ask for it."""
    import torch
    from transformers import Sam2Model, Sam2Processor

    device = pick_device()
    processor = Sam2Processor.from_pretrained(model)
    model = Sam2Model.from_pretrained(model).to(device).eval()
    return (processor, model, device)


def segmenter_for(model: str, loaded: dict):
    """The checkpoints this run has: a second one is read only when a row asks for it."""
    if model not in loaded:
        loaded[model] = load_segmenter(model)
        print(f"model={model} device={pick_device()}", flush=True)
    return loaded[model]


def sam_union(rgb, boxes: list[list[float]], segmenter, select: str, slack: float) -> np.ndarray:
    """The silhouette one row's prompt boxes give SAM, as a single boolean mask.

    This is the whole model call, in one place, so everything around it -- which scan, which boxes,
    which checkpoint, what is joined on afterwards -- is data a test can read without weights.
    """
    import torch

    processor, model, device = segmenter
    with torch.inference_mode():
        inputs = processor(images=rgb, input_boxes=[boxes], return_tensors="pt")
        inputs = {key: value.to(device) if hasattr(value, "to") else value for key, value in inputs.items()}
        outputs = model(**inputs, multimask_output=True)
        masks = processor.post_process_masks(
            outputs.pred_masks.cpu(), inputs["original_sizes"].cpu()
        )[0]
        if select == "largest":
            areas = [(box[2] - box[0]) * (box[3] - box[1]) for box in boxes]
            return union_largest_masks(masks, outputs.iou_scores, slack, areas)
        return union_best_masks(masks, outputs.iou_scores)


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
    parser.add_argument(
        "--overrides",
        type=Path,
        default=OVERRIDES,
        help=f"reviewed rows that replace the grounding row of their version (default {OVERRIDES})",
    )
    parser.add_argument(
        "--no-overrides",
        action="store_true",
        help="ignore the reviewed rows and build every grounding row",
    )
    parser.add_argument(
        "--only-overrides",
        action="store_true",
        help="build just the reviewed versions, and nothing else; needs --out",
    )
    parser.add_argument(
        "--sharpest-scan",
        action="store_true",
        help="build a grounding row on the scan of its version that holds the most pixels",
    )
    parser.add_argument(
        "--cards",
        type=Path,
        default=None,
        help="card list (ct_id,version,image) naming a version's printings, for --sharpest-scan",
    )
    args = parser.parse_args(argv)
    resolve_prompt_options(parser, args)
    if args.only_overrides and args.out.resolve() == OUT.resolve():
        parser.error("--only-overrides needs --out: a trial must not land on the served set")
    args.objects, args.out = resolve_dirs(args.objects, args.out)

    overrides = {} if args.no_overrides else load_overrides(args.overrides)
    rows = grounding_rows(args.jsonl, args.only_overrides)
    jobs = build_jobs(rows, overrides, args.only_overrides)
    if args.limit:
        jobs = jobs[: max(0, args.limit)]
    args.out.mkdir(parents=True, exist_ok=True)
    printings = version_scans(args.cards) if args.sharpest_scan else {}
    print(f"rows {len(jobs)} model={MODEL} device={pick_device()}", flush=True)

    segmenters: dict = {}
    moved = 0
    for index, job in enumerate(jobs, start=1):
        version = safe_version(job["version"])
        dest = args.out / f"{version}.webp"
        if dest.is_file() and dest.stat().st_size:
            continue
        override, row = job["override"], job["row"]
        if override is not None:
            # The scan a person reviewed the silhouette on is part of the review, so no printing
            # search, however sharp, replaces it.
            image_key = override["scan_file"]
        else:
            image_key = row["image_key"]
            if args.sharpest_scan:
                sharper = sharpest_scan(args.objects, image_key, printings.get(version) or [])
                if sharper != image_key:
                    image_key, moved = sharper, moved + 1
        source = args.objects / image_key
        with Image.open(source) as image:
            rgb = image.convert("RGB")
        figures = (override if override is not None else row)["figures"]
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
        if override is None and not boxes:
            write_mask(np.zeros((rgb.height, rgb.width), dtype=bool), dest)
            continue
        union = None
        if boxes:
            model = model_for(override) if override is not None else MODEL
            chosen = override["select"] if override is not None else None
            select = chosen or args.select
            union = sam_union(rgb, boxes, segmenter_for(model, segmenters), select, args.slack)
        if override is None:
            write_mask(union if args.no_clean else clean_mask(union, keep_boxes=keep_boxes), dest)
        else:
            clean = not args.no_clean if override["clean"] is None else override["clean"]
            alpha = reviewed_alpha(union, override, rgb.width, rgb.height, clean, keep_boxes)
            write_alpha(alpha, dest)
        print(f"{index}/{len(jobs)} {version} figures={len(figures)} prompts={len(boxes)}", flush=True)

    for job in jobs:
        override = job["override"]
        if override is not None:
            print(
                f"override {override['version']} model={model_for(override)} "
                f"figures={len(override['figures'])} shapes={len(override['shapes'])}",
                flush=True,
            )
    if args.sharpest_scan:
        print(f"sharpest scan switched={moved}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
