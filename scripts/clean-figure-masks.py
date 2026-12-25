#!/usr/bin/env python3
"""Retro-clean already-built SAM figure masks into a parallel directory.

Reads every WebP in ``--src`` and writes the ``clean_mask`` result to ``--out``,
so the before/after sets can be reviewed and uploaded without re-running SAM
inference.  The builder now cleans on write; this job only exists for masks
produced before that change, and for re-cleaning with a changed rule.

``--out`` must differ from ``--src``: this job skips a mask it already wrote, so
cleaning into the directory it reads would quietly do nothing.  The attached-part
rules read the prompt box, so pass the grounding ``--jsonl`` together with
``--whole-creature`` (docs/FIGURE_MASKS.md, "Cleanup that keeps attached parts");
without them every mask is cleaned on size alone, which is what runs today.

``--rects FILE.jsonl`` additionally cuts every full-art silhouette to the rectangle its
card's painting is visible through, so the printed text the figure is painted under lifts
with it (docs/FIGURE_MASKS.md, "Printed text under the silhouette").  A version's rectangle is
the one measured on the scan its grounding row names, and only when that scan is unknown does
it fall back to the median of the version's cards.  The cut lands ``--clip-margin`` thousandths
of the card above the rectangle's bottom, because a card's last text line starts above the line
the frame draws.  ``--rects`` is off by default, and a run without it writes the same bytes it
wrote before the option existed; a run with it has to name its ``--out``, so a first clip can
never land on the directory the site reads.

``--clip-only`` clips without cleaning.  The served silhouettes were cut by an earlier procedure,
so running the whole clean-up over them changes cards that need nothing; ``--clip-only`` reads
each mask as it is, cuts it to its window with the same soft bottom, drops the small pieces the
cut tore off the body, and copies every mask it has no rectangle for byte for byte.  It needs
``--rects``, since without a rectangle it would be a copy.
"""
from __future__ import annotations

import argparse
import importlib.util
import multiprocessing as mp
from pathlib import Path

import numpy as np
from PIL import Image

BUILDER = Path(__file__).with_name("build-artwork-figure-masks.py")

_BUILDER_MOD = None

# The bottom of the picture is a printed text line, not the edge of a drawing, so a silhouette
# cut there must not read as a line drawn across the figure: the last rows of the kept body
# fade over 1% of the card instead of stopping.
BOTTOM_RAMP_CARD_FRACTION = 0.01
# A card's first attack row is printed *inside* the illustration, so a cut on the frame's own
# bottom edge leaves that row's top on the silhouette. 12 thousandths is above a printed line and
# below the belly of a creature that reaches the bottom of its painting.
CLIP_MARGIN_THOUSANDTHS = 12
# A clip-only run re-joins nothing, so it has to undo what the cut itself did: a piece the cut
# separated from the body and that is under 2% of it is a strip of the text band, not a part.
LOOSE_PIECE_SHARE = 0.02


def load_builder():
    """The builder module, once per process: a pool worker starts without one."""
    global _BUILDER_MOD
    if _BUILDER_MOD is None:
        spec = importlib.util.spec_from_file_location("build_artwork_figure_masks", BUILDER)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        _BUILDER_MOD = module
    return _BUILDER_MOD


def load_figures(builder, path: Path | None) -> dict[str, list[dict]]:
    """Each version's grounded figures, in 0..1000 card coordinates.

    The figures travel whole, not the bare ``box`` of each: ``prompt_boxes`` is given a row's
    figures, and reading the rows through ``load_rows`` means a retro-clean sees the same
    figures the build prompted with, card thumbnails and duplicate boxes already gone.
    """
    if path is None:
        return {}
    grounded = {}
    for row in builder.load_rows(path):
        figures = row.get("figures") or []
        if figures:
            grounded[str(row["version"])] = figures
    return grounded


def keep_boxes(builder, figures, width: int, height: int, pad: float, gap: float):
    """The prompt boxes of one row, from its figures, exactly as the builder computes them."""
    if not figures:
        return None
    return builder.prompt_boxes(figures, width, height, pad, gap)


def clip_rect(rects: dict[str, dict], version: str) -> list[float] | None:
    """The picture rectangle one version is cut to, or None to leave its mask whole.

    Only a full-art version is cut: on a window card the text never sat on the painting, so
    there is nothing for the silhouette to have picked up, and cutting would take the frame's
    own background off a mask that is already right.
    """
    entry = rects.get(version)
    if not entry or not entry.get("full_art"):
        return None
    return list(entry["rect"])


def hard_clip(alpha: np.ndarray, rect: list[int]) -> np.ndarray:
    """The 8-bit alpha inside ``rect`` pixels, everything outside it transparent."""
    left, top, right, bottom = rect
    kept = np.zeros_like(alpha)
    kept[top:bottom, left:right] = alpha[top:bottom, left:right]
    return kept


def fade_bottom(alpha: np.ndarray, rect: list[int]) -> np.ndarray:
    """Ease the kept rows out over the last ``BOTTOM_RAMP_CARD_FRACTION`` of the card.

    A row one ramp-height above the cut is untouched, so the fade sits on the cut alone and
    the figure's own body keeps the alpha the mask gave it.
    """
    left, top, right, bottom = rect
    faded = alpha.copy()
    ramp = max(1, round(BOTTOM_RAMP_CARD_FRACTION * alpha.shape[0]))
    first = max(top, bottom - ramp)
    if bottom > first and right > left:
        block = faded[first:bottom, left:right].astype(np.float64)
        weights = (bottom - np.arange(first, bottom)) / (ramp + 1)
        faded[first:bottom, left:right] = (block * weights[:, None]).astype(np.uint8)
    return faded


def clip_to_rect(alpha: np.ndarray, rect: list[int]) -> np.ndarray:
    """Cut the picture rectangle out of an 8-bit alpha and soften the bottom of the cut."""
    return fade_bottom(hard_clip(alpha, rect), rect)


def clip_margin(rect: list[int], margin: float, height: int) -> list[int]:
    """Move a window's bottom up by ``margin`` thousandths of the card's height.

    The raised line is the window the cut and the ramp both run on, so the fade sits above the
    print it is meant to hide rather than at the frame's edge.  A window is never emptied: one row
    of the creature survives, because an empty one is a silhouette erased.
    """
    left, top, right, bottom = rect
    rows = round(margin * height / 1000)
    return [left, top, right, min(height, max(top + 1, bottom - rows))]


def drop_cut_pieces(cut: np.ndarray, source: np.ndarray, floor: float) -> np.ndarray:
    """Transparent where the cut left a piece under ``floor`` of the largest piece.

    A clip only takes away, so every piece of ``cut`` lies inside one piece of ``source``: the
    piece that shares the body's source label was whole until this cut and is what the cut tore
    off.  A piece that was already detached in the source is not this function's business -- the
    mode that reaches it re-joins nothing, and a detached flame or a foil sparkle is a part of the
    mask the earlier build chose to keep.
    """
    from scipy import ndimage

    kept = np.asarray(cut) > 0
    pieces, count = ndimage.label(kept, structure=np.ones((3, 3), dtype=int))
    if count < 2:
        return cut
    bodies, _ = ndimage.label(np.asarray(source) > 0, structure=np.ones((3, 3), dtype=int))
    sizes = np.bincount(pieces.ravel())
    body = int(np.argmax(sizes[1:])) + 1
    home = int(bodies[pieces == body][0])
    gone = np.zeros(kept.shape, dtype=bool)
    for piece in range(1, count + 1):
        if piece == body or sizes[piece] >= floor * sizes[body]:
            continue
        region = pieces == piece
        if int(bodies[region][0]) != home:
            continue
        gone |= region
    if not gone.any():
        return cut
    softened = np.array(cut, dtype=np.uint8)
    softened[gone] = 0
    return softened


def clip_only_alpha(alpha: np.ndarray, rect: list[int]) -> np.ndarray:
    """The window with a softened bottom, minus the strips the cut tore off the body."""
    return drop_cut_pieces(clip_to_rect(alpha, rect), alpha, LOOSE_PIECE_SHARE)


def copy_whole(src: Path, out: Path, name: str) -> None:
    """The mask's own bytes, in the destination directory.

    A clip-only run has no reason to re-encode a mask it was not asked to change: lossless WebP
    round-trips through a decoder, not through a no-op, so a rewritten file is a changed file.
    """
    target = out / name
    tmp = target.with_name(target.name + ".tmp")
    tmp.write_bytes((src / name).read_bytes())
    tmp.replace(target)


def clean_one(job: tuple) -> tuple[str, bool]:
    """``(src, out, name, figures, pad, gap, rect, margin, clip_only) -> (name, ok)``.

    Everything a worker needs travels in the job, so the pool carries no assumption
    about what the parent process happened to set: it cleans with the same box, or with
    none, as the run that started it, and it cuts to the same rectangle, raised by the same
    margin, or to none.

    A mask that is cut is cleaned again afterwards: the cut can leave a strip of body
    that was held to the creature by pixels below the picture, and an island the size rule
    once kept for being near them is litter the moment they are gone.  ``clip_only`` skips that
    second clean -- the served mask is the answer to a different question, and re-asking it is
    what moved a framed Squirtle's flowers -- and reaches only the pieces this cut separated.
    """
    src, out, name, figures, pad, gap, rect, margin, clip_only = job
    try:
        builder = load_builder()
        if clip_only and rect is None:
            copy_whole(src, out, name)
            return name, True
        with Image.open(src / name) as image:
            alpha = np.asarray(image.getchannel("A"))
        height, width = alpha.shape
        pixels = (
            clip_margin(builder.rect_pixels(rect, width, height), margin, height)
            if rect is not None else None
        )
        if clip_only:
            builder.write_alpha(clip_only_alpha(alpha, pixels), out / name)
            return name, True
        boxes = keep_boxes(builder, figures, width, height, pad, gap)
        cleaned = builder.clean_mask(alpha > 0, keep_boxes=boxes)
        if pixels is None:
            builder.write_mask(cleaned, out / name)
            return name, True
        cut = hard_clip(builder.mask_alpha(cleaned), pixels)
        rest = builder.clean_mask(cut > 0, keep_boxes=boxes)
        builder.write_alpha(fade_bottom(hard_clip(builder.mask_alpha(rest), pixels), pixels), out / name)
        return name, True
    except Exception:  # noqa: BLE001 - leave the source untouched on any failure
        return name, False


def main(argv: list[str] | None = None) -> int:
    builder = load_builder()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--src", type=Path, default=None, help="default: leftovers/figure-masks")
    parser.add_argument("--out", type=Path, default=None, help="default: leftovers/figure-masks-clean")
    parser.add_argument("--jsonl", type=Path, default=None, help="grounding rows: the boxes the island rule reads")
    parser.add_argument(
        "--rects",
        type=Path,
        default=None,
        help="picture rectangles JSONL (ct_id, version, layout, usable, rect, image_key): cuts a "
             "full-art silhouette to its painting, so printed text does not lift with the figure",
    )
    parser.add_argument(
        "--cards",
        type=Path,
        default=None,
        help="leftover card list CSV (ct_id, version, layout): the version of a rect record "
             "that carries none (read with --rects)",
    )
    parser.add_argument(
        "--clip-margin",
        type=float,
        default=CLIP_MARGIN_THOUSANDTHS,
        help=f"thousandths of the card to cut above the rectangle's bottom, so the last printed "
             f"line does not stay on the silhouette (default: {CLIP_MARGIN_THOUSANDTHS})",
    )
    parser.add_argument(
        "--clip-only",
        action="store_true",
        help="no clean-up: cut each mask to its window, drop the pieces the cut tore off the body, "
             "and copy every mask with no window byte for byte",
    )
    builder.add_prompt_options(parser)
    parser.add_argument("--workers", type=int, default=8, help="1 cleans in this process, more use a pool")
    args = parser.parse_args(argv)
    if args.workers < 1:
        parser.error("--workers must be at least 1")
    if args.clip_only and args.rects is None:
        parser.error("--clip-only needs --rects: with no window to cut to it is only a copy")
    if args.cards is not None and args.rects is None:
        parser.error("--cards is the version list of --rects: pass --rects with it")
    if args.rects is not None:
        # A clipped set is always compared against the served one before it replaces anything,
        # so the destination is never guessed, and it is never the directory the CDN mirrors.
        if args.out is None:
            parser.error("--rects needs --out: a clipped set goes to a new directory")
        if not args.rects.is_file():
            parser.error(f"--rects is not a file: {args.rects}")
        if args.cards is not None and not args.cards.is_file():
            parser.error(f"--cards is not a file: {args.cards}")
    builder.resolve_prompt_options(parser, args)

    src = args.src or (builder.REPLICA / "figure-masks")
    out = args.out or (builder.REPLICA / "figure-masks-clean")
    builder.resolve_dirs(src, out, "--src")
    # The box is part of the same change as the geometry, so it travels with the flag.
    grounded = load_figures(builder, args.jsonl) if builder.prompt_geometry_wanted(args) else {}
    # A silhouette is drawn on one scan, and that scan's own window is the only rectangle that
    # fits it, so the grounding rows are what picks the record out of the version's cards.
    rects, summary = (
        builder.picture_rects(
            args.rects,
            builder.load_cards(args.cards),
            builder.row_scans(builder.load_rows(args.jsonl)) if args.jsonl is not None else {},
        )
        if args.rects is not None else ({}, {})
    )
    out.mkdir(parents=True, exist_ok=True)

    paths = [
        path for path in sorted(src.glob("*.webp"))
        if not (out / path.name).is_file() or not (out / path.name).stat().st_size
    ]
    jobs = [
        (src, out, path.name, grounded.get(path.stem, []), args.box_pad, args.merge_gap,
         clip_rect(rects, path.stem), args.clip_margin, args.clip_only)
        for path in paths
    ]
    print(f"{len(jobs)} masks to clean -> {out}", flush=True)
    if args.rects is not None:
        clipped = sum(1 for job in jobs if job[6] is not None)
        print(
            f"rects records={summary['records']} usable={summary['usable']} "
            f"by_scan={summary['by_scan']} by_agreement={summary['by_agreement']} "
            f"not_clipped={summary['not_clipped']} without_version={summary['no_version']}",
            flush=True,
        )
        print(f"clipped to the picture: {clipped}; written whole: {len(jobs) - clipped}", flush=True)
        if args.clip_only:
            print(
                f"clip only: no clean-up, the bottom raised {args.clip_margin} thousandths, and a "
                f"mask with no window copied as it is",
                flush=True,
            )

    done = failed = 0

    def count(ok: bool) -> None:
        nonlocal done, failed
        done += 1
        failed += 0 if ok else 1
        if done % 1000 == 0 or done == len(jobs):
            print(f"{done}/{len(jobs)} failed={failed}", flush=True)

    if args.workers > 1:
        # spawn, not fork: a job is self-contained, so a worker needs nothing inherited,
        # and it cannot start with half the parent's interpreter state by accident.
        with mp.get_context("spawn").Pool(args.workers) as pool:
            for _, ok in pool.imap_unordered(clean_one, jobs, chunksize=16):
                count(ok)
    else:
        # One worker is already serial, so the pool buys nothing: do the job here, where
        # a function loaded from a hyphenated file is reachable without being importable.
        for job in jobs:
            count(clean_one(job)[1])
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
