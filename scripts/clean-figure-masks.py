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


def clean_one(job: tuple) -> tuple[str, bool]:
    """``(src, out, name, figures, pad, gap) -> (name, ok)``.

    Everything a worker needs travels in the job, so the pool carries no assumption
    about what the parent process happened to set: it cleans with the same box, or with
    none, as the run that started it.
    """
    src, out, name, figures, pad, gap = job
    try:
        builder = load_builder()
        with Image.open(src / name) as image:
            alpha = np.asarray(image.getchannel("A")) > 0
        boxes = keep_boxes(builder, figures, alpha.shape[1], alpha.shape[0], pad, gap)
        builder.write_mask(builder.clean_mask(alpha, keep_boxes=boxes), out / name)
        return name, True
    except Exception:  # noqa: BLE001 - leave the source untouched on any failure
        return name, False


def main(argv: list[str] | None = None) -> int:
    builder = load_builder()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--src", type=Path, default=None, help="default: leftovers/figure-masks")
    parser.add_argument("--out", type=Path, default=None, help="default: leftovers/figure-masks-clean")
    parser.add_argument("--jsonl", type=Path, default=None, help="grounding rows: the boxes the island rule reads")
    builder.add_prompt_options(parser)
    parser.add_argument("--workers", type=int, default=8, help="1 cleans in this process, more use a pool")
    args = parser.parse_args(argv)
    if args.workers < 1:
        parser.error("--workers must be at least 1")
    builder.resolve_prompt_options(parser, args)

    src = args.src or (builder.REPLICA / "figure-masks")
    out = args.out or (builder.REPLICA / "figure-masks-clean")
    builder.resolve_dirs(src, out, "--src")
    # The box is part of the same change as the geometry, so it travels with the flag.
    grounded = load_figures(builder, args.jsonl) if builder.prompt_geometry_wanted(args) else {}
    out.mkdir(parents=True, exist_ok=True)

    jobs = [
        (src, out, path.name, grounded.get(path.stem, []), args.box_pad, args.merge_gap)
        for path in sorted(src.glob("*.webp"))
        if not (out / path.name).is_file() or not (out / path.name).stat().st_size
    ]
    print(f"{len(jobs)} masks to clean -> {out}", flush=True)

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
