"""Every test of the figure-mask pipeline: the builder's prompt geometry, its candidate
choice and cleanup, the reviewed rows that replace a grounding row, the retro-cleaner, and
the QA gate's part checks.

Run it the way the other ``scripts/*.test.py`` files run -- ``python3 -B
scripts/build-artwork-figure-masks.test.py`` from the repository root -- or from
``scripts/`` by file path, ``python -m unittest build-artwork-figure-masks.test.py``.

Each script is loaded once, by path, through ``load``: these file names carry hyphens, so
``import`` cannot reach them and the module object is what every test calls into. That is
also why the cleaner's pool is not exercised here -- a spawn worker re-imports ``clean_one``
by module name, which a hyphenated file has no -- so the box rules are tested through
``--workers 1`` and through the job tuple itself.
"""
import argparse
import contextlib
import importlib.util
import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import numpy as np
import torch
from PIL import Image


def load(file_name: str, module_name: str):
    """One script, executed once, and returned as its module."""
    spec = importlib.util.spec_from_file_location(module_name, Path(__file__).with_name(file_name))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


MOD = load("build-artwork-figure-masks.py", "build_artwork_figure_masks")
CLEAN = load("clean-figure-masks.py", "clean_figure_masks")
QA = load("qa-figure-masks.py", "qa_figure_masks")
QWEN = load("qwen-artwork-figures.py", "qwen_artwork_figures")

# Bytes no image library can read: the cleaner's mask, the gate's mask and the gate's scan
# each get one, to show a bad file is its own row's failure.
NOT_A_WEBP = b"not a webp at all"


def rounded(boxes):
    return [[round(value, 3) for value in box] for box in boxes]


def parse(*argv, select=True):
    """Parse the shared prompt options the way ``main`` does, and return them."""
    parser = argparse.ArgumentParser()
    MOD.add_prompt_options(parser, select=select)
    with contextlib.redirect_stderr(io.StringIO()):
        args = parser.parse_args(list(argv))
        return MOD.resolve_prompt_options(parser, args)


class ArtworkFigureMasksTest(unittest.TestCase):
    def test_boxes_map_from_normalized_full_card(self):
        figures = [{"box": [100, 200, 900, 800]}]
        self.assertEqual(MOD.pixel_boxes(figures, 500, 700), [[50, 140, 450, 560]])

    def test_union_uses_best_candidate_per_figure(self):
        masks = torch.zeros((2, 3, 4, 4))
        masks[0, 1, 0, 0] = 1
        masks[1, 2, 3, 3] = 1
        scores = torch.tensor([[0.1, 0.9, 0.2], [0.1, 0.2, 0.8]])
        union = MOD.union_best_masks(masks, scores)
        self.assertTrue(union[0, 0])
        self.assertTrue(union[3, 3])
        self.assertEqual(int(union.sum()), 2)

    def test_sanitize_removes_evolution_thumbnail_and_duplicate(self):
        figures = [
            {"label": "Oddish icon", "box": [75, 88, 170, 152]},
            {"label": "Gloom", "box": [217, 171, 750, 473]},
            {"label": "Gloom duplicate", "box": [217, 171, 750, 473]},
        ]
        self.assertEqual(
            MOD.sanitize_figures(figures),
            [{"label": "Gloom", "box": [217, 171, 750, 473]}],
        )

    def test_sanitize_keeps_small_cameo_inside_artwork(self):
        cameo = {"label": "Hoppip", "box": [88, 211, 325, 380]}
        self.assertEqual(MOD.sanitize_figures([cameo]), [cameo])

    def test_webp_uses_transparency_not_a_rectangle(self):
        mask = np.zeros((4, 5), dtype=bool)
        mask[1:3, 2] = True
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "v1.webp"
            MOD.write_mask(mask, path)
            with Image.open(path) as image:
                alpha = np.asarray(image.getchannel("A"))
            self.assertEqual(int((alpha > 0).sum()), 2)

    def test_clean_fills_small_interior_holes(self):
        mask = np.zeros((30, 30), dtype=bool)
        mask[5:25, 5:25] = True
        mask[12:16, 12:16] = False
        cleaned = MOD.clean_mask(mask)
        self.assertTrue(cleaned[13, 13])
        self.assertEqual(int(cleaned.sum()), 400)

    def test_clean_keeps_large_open_gaps(self):
        mask = np.zeros((40, 40), dtype=bool)
        mask[:5, :] = True
        mask[-5:, :] = True
        mask[:, :2] = True
        mask[:, -2:] = True
        cleaned = MOD.clean_mask(mask)
        self.assertFalse(cleaned[20, 20])
        self.assertGreaterEqual(int(cleaned.sum()), int(mask.sum()))

    def test_clean_drops_speck_islands_keeps_second_figure(self):
        mask = np.zeros((200, 200), dtype=bool)
        mask[10:60, 10:60] = True
        mask[100:130, 100:130] = True
        mask[190, 190] = True
        mask[5, 180] = True
        cleaned = MOD.clean_mask(mask)
        self.assertTrue(cleaned[110, 110])
        self.assertFalse(cleaned[190, 190])
        self.assertFalse(cleaned[5, 180])
        self.assertEqual(int(cleaned.sum()), 3400)


class PromptGeometryTest(unittest.TestCase):
    def test_grounding_boxes_map_to_pixels_unpadded(self):
        figures = [{"box": [100, 200, 900, 800]}]
        self.assertEqual(MOD.pixel_boxes(figures, 500, 700), [[50, 140, 450, 560]])

    def test_boxes_are_ordered_and_clamped_to_the_picture(self):
        # A row can carry the corners the wrong way round or a box past the card edge;
        # SAM takes an in-picture rectangle, and an out-of-picture one reads as empty.
        self.assertEqual(MOD.pixel_boxes([{"box": [900, 500, 100, 200]}], 200, 300), [[20, 60, 180, 150]])
        self.assertEqual(MOD.pixel_boxes([{"box": [1050, 20, 1100, 60]}], 200, 300), [[200.0, 6.0, 200.0, 18.0]])

    def test_boxes_grow_outward_by_their_own_span(self):
        padded = MOD.pad_boxes([[40.0, 60.0, 160.0, 260.0]], 200, 300, MOD.BOX_PAD_FRACTION)
        # 2% of a 120x200 box is 2.4x4 px, and the image floor of 1.2% is 2.4x3.6 px.
        self.assertEqual(rounded(padded), [[37.6, 56.0, 162.4, 264.0]])

    def test_the_image_floor_is_capped_for_small_boxes(self):
        # A 30-px cameo on a 920-wide scan: the floor alone would be 11 px a side, which
        # is a different subject rather than a margin, so the span cap holds it to 4.5 px.
        padded = MOD.pad_boxes([[100.0, 200.0, 130.0, 230.0]], 920, 1280, MOD.BOX_PAD_FRACTION)
        self.assertEqual(rounded(padded), [[95.5, 195.5, 134.5, 234.5]])

    def test_padding_clamps_at_the_image_edge(self):
        padded = MOD.pad_boxes(
            [[1.0, 2.0, 21.0, 22.0], [180.0, 290.0, 200.0, 300.0]], 200, 300, MOD.BOX_PAD_FRACTION
        )
        self.assertEqual(rounded(padded), [[0.0, 0.0, 23.4, 25.0], [177.6, 288.5, 200.0, 300.0]])

    def test_a_clamped_prompt_box_stays_a_box(self):
        # SAM rejects an empty rectangle, so a box clamped away from the picture
        # still has to keep one pixel of span.
        padded = MOD.pad_boxes([[-5.0, -5.0, -4.0, -4.0]], 200, 300, MOD.BOX_PAD_FRACTION)
        self.assertEqual(rounded(padded), [[0.0, 0.0, 1.0, 1.0]])

    def test_no_padding_returns_the_grounding_box(self):
        self.assertEqual(
            MOD.pad_boxes([[40.0, 60.0, 160.0, 260.0]], 200, 300, 0), [[40.0, 60.0, 160.0, 260.0]]
        )

    def test_boxes_of_one_creature_prompt_once(self):
        body = [[40.0, 120.0, 160.0, 260.0]]
        cloud = [[55.0, 60.0, 145.0, 122.0]]
        merged = MOD.merge_boxes(body + cloud, 200, 300, MOD.BOX_MERGE_GAP_IMAGE_FRACTION)
        self.assertEqual(rounded(merged), [[40.0, 60.0, 160.0, 260.0]])

    def test_merging_reaches_across_a_two_pixel_gap(self):
        # 0.8% of a 300-px scan is 2.4 px, so a cloud grounded 2 px off the body is
        # one creature, while the cameo two rows further away is not.
        body = [[40.0, 120.0, 160.0, 260.0]]
        cloud = [[55.0, 60.0, 145.0, 118.0]]
        self.assertEqual(
            rounded(MOD.merge_boxes(body + cloud, 200, 300, MOD.BOX_MERGE_GAP_IMAGE_FRACTION)),
            [[40.0, 60.0, 160.0, 260.0]],
        )

    def test_a_far_cameo_keeps_its_own_prompt(self):
        boxes = [[40.0, 120.0, 160.0, 260.0], [5.0, 5.0, 25.0, 25.0]]
        self.assertEqual(MOD.merge_boxes(boxes, 200, 300, MOD.BOX_MERGE_GAP_IMAGE_FRACTION), boxes)

    def test_merging_is_transitive(self):
        boxes = [[10.0, 10.0, 40.0, 40.0], [38.0, 38.0, 70.0, 70.0], [68.0, 68.0, 90.0, 90.0]]
        self.assertEqual(
            rounded(MOD.merge_boxes(boxes, 200, 200, MOD.BOX_MERGE_GAP_IMAGE_FRACTION)),
            [[10.0, 10.0, 90.0, 90.0]],
        )

    def test_no_merge_gap_keeps_the_prompts_apart(self):
        boxes = [[40.0, 120.0, 160.0, 260.0], [55.0, 60.0, 145.0, 122.0]]
        self.assertEqual(MOD.merge_boxes(boxes, 200, 300, 0), boxes)

    def test_a_merged_creature_is_prompted_next_to_its_own_boxes(self):
        # Tag Team: two touching animals. The union prompt is added to the two grounded
        # ones, so neither creature is ever one candidate choice away from being lost.
        figures = [{"box": [250, 300, 520, 640]}, {"box": [505, 300, 780, 640]}]
        grounded = MOD.pixel_boxes(figures, 200, 300)
        boxes = MOD.prompt_boxes(figures, 200, 300, MOD.BOX_PAD_FRACTION, MOD.BOX_MERGE_GAP_IMAGE_FRACTION)
        self.assertEqual(len(boxes), 3)
        self.assertEqual(boxes[:2], MOD.pad_boxes(grounded, 200, 300, MOD.BOX_PAD_FRACTION))
        self.assertLessEqual(boxes[2][0], boxes[0][0])
        self.assertGreaterEqual(boxes[2][2], boxes[1][2])

    def test_a_solo_creature_is_prompted_once(self):
        figures = [{"box": [250, 300, 750, 640]}]
        self.assertEqual(
            len(MOD.prompt_boxes(figures, 200, 300, MOD.BOX_PAD_FRACTION, MOD.BOX_MERGE_GAP_IMAGE_FRACTION)),
            1,
        )


class PromptOptionsTest(unittest.TestCase):
    def test_the_defaults_are_the_prompts_and_candidate_that_ship_today(self):
        args = parse()
        self.assertEqual((args.box_pad, args.merge_gap, args.select), (0.0, 0.0, "best"))
        self.assertFalse(MOD.prompt_geometry_wanted(args))
        figures = [{"box": [100, 200, 900, 800]}]
        # No padding, no merging, no creature box for the cleanup.
        self.assertEqual(
            MOD.prompt_boxes(figures, 500, 700, args.box_pad, args.merge_gap),
            MOD.pixel_boxes(figures, 500, 700),
        )

    def test_one_flag_turns_the_geometry_on(self):
        args = parse("--whole-creature")
        self.assertEqual(
            (args.box_pad, args.merge_gap, args.select),
            (MOD.BOX_PAD_FRACTION, MOD.BOX_MERGE_GAP_IMAGE_FRACTION, "largest"),
        )
        self.assertTrue(MOD.prompt_geometry_wanted(args))

    def test_an_explicit_option_beats_the_default_it_replaces(self):
        args = parse("--box-pad", "0.05")
        self.assertEqual((args.box_pad, args.merge_gap, args.select), (0.05, 0.0, "best"))
        self.assertTrue(MOD.prompt_geometry_wanted(args))
        args = parse("--whole-creature", "--select", "best")
        self.assertEqual(args.select, "best")
        self.assertTrue(MOD.prompt_geometry_wanted(args))

    def test_a_fraction_that_is_not_a_margin_is_refused(self):
        for argv in (["--box-pad", "-5"], ["--box-pad", "0.9"], ["--merge-gap", "1"]):
            with self.subTest(argv=argv), self.assertRaises(SystemExit):
                parse(*argv)


class CandidateChoiceTest(unittest.TestCase):
    def test_widest_confident_candidate_beats_the_best_scored_part(self):
        # SAM's three candidates here are wing (best score, tiny), body (close second,
        # whole animal) and a background slab (widest, not confident).
        scores = [0.90, 0.85, 0.50]
        areas = [100, 900, 4000]
        self.assertEqual(MOD.choose_confident_candidate(scores, areas, MOD.CANDIDATE_SLACK), 1)

    def test_an_unconfident_candidate_never_wins_on_area_alone(self):
        self.assertEqual(MOD.choose_confident_candidate([0.90, 0.40], [100, 9000], 0.15), 0)

    def test_equal_area_falls_to_the_earlier_candidate(self):
        self.assertEqual(MOD.choose_confident_candidate([0.90, 0.90], [500, 500], 0.15), 0)

    def test_slack_is_measured_from_the_best_score(self):
        self.assertEqual(MOD.choose_confident_candidate([0.30, 0.20], [100, 900], 0.15), 1)
        self.assertEqual(MOD.choose_confident_candidate([0.30, 0.20], [100, 900], 0.05), 0)

    def test_a_candidate_that_fills_the_prompt_is_not_the_creature(self):
        # A padded box over a plain sky: the widest confident candidate is the prompt
        # itself, and the hover would lift nothing but background.
        scores, areas, box = [0.90, 0.85, 0.80], [300, 1000, 10000], 10000
        self.assertEqual(MOD.choose_confident_candidate(scores, areas, 0.15, box), 1)
        self.assertEqual(MOD.choose_confident_candidate(scores, areas, 0.15), 2)

    def test_a_box_no_candidate_left_falls_back_to_the_widest(self):
        self.assertEqual(MOD.choose_confident_candidate([0.90, 0.85], [9500, 10000], 0.15, 10000), 1)


class CleanupTest(unittest.TestCase):
    def mask(self):
        # A body with one small island 4 px above it and one far island of the same
        # size: the builder must keep the near part and drop the far speck.
        mask = np.zeros((200, 200), dtype=bool)
        mask[80:160, 60:140] = True
        mask[72:77, 100:105] = True
        mask[20:25, 20:25] = True
        return mask

    def whole_card(self):
        return [[0.0, 0.0, 200.0, 200.0]]

    def test_a_near_part_survives_only_when_the_run_has_a_box(self):
        self.assertTrue(MOD.clean_mask(self.mask(), keep_boxes=self.whole_card())[74, 102])
        self.assertFalse(MOD.clean_mask(self.mask())[74, 102])

    def test_far_speck_of_the_same_size_is_removed(self):
        self.assertFalse(MOD.clean_mask(self.mask(), keep_boxes=self.whole_card())[22, 22])
        self.assertFalse(MOD.clean_mask(self.mask())[22, 22])

    def test_part_inside_the_prompt_box_survives_below_the_area_floor(self):
        mask = np.zeros((200, 200), dtype=bool)
        mask[90:140, 80:130] = True       # 2500 px body
        mask[60:65, 100:106] = True       # 30 px part: under the 32 px floor, 1% of the body
        mask[180:185, 30:36] = True       # 30 px of litter, outside the box
        box = [[50.0, 50.0, 150.0, 150.0]]
        kept = MOD.clean_mask(mask, keep_boxes=box)
        self.assertTrue(kept[62, 102])
        self.assertFalse(kept[182, 32])
        dropped = MOD.clean_mask(mask)
        self.assertFalse(dropped[62, 102])
        self.assertFalse(dropped[182, 32])

    def test_the_island_rule_reads_the_box_that_holds_it(self):
        # Two creatures grounded apart, and a 28-px speck of holofoil between them: the
        # union of their boxes holds the speck, neither creature's box does.
        mask = np.zeros((200, 200), dtype=bool)
        mask[90:140, 20:70] = True
        mask[90:140, 130:180] = True
        mask[10:14, 94:101] = True
        creatures = [[15.0, 85.0, 75.0, 145.0], [125.0, 85.0, 185.0, 145.0]]
        self.assertFalse(MOD.clean_mask(mask, keep_boxes=creatures)[11, 96])
        # Grounded as a third creature, the same pixels are a part of something.
        self.assertTrue(MOD.clean_mask(mask, keep_boxes=creatures + [[90.0, 5.0, 105.0, 20.0]])[11, 96])

    def test_an_island_bigger_than_a_tiny_body_is_not_a_part_of_it(self):
        mask = np.zeros((60, 60), dtype=bool)
        mask[20:30, 20:30] = True        # 100 px body
        mask[10:14, 34:41] = True        # 28 px: past a quarter of a 100-px body, so litter
        mask[40:43, 34:37] = True        # 9 px: part-sized, inside the same box
        kept = MOD.clean_mask(mask, keep_boxes=[[5.0, 5.0, 55.0, 55.0]])
        self.assertFalse(kept[11, 36])
        self.assertTrue(kept[41, 35])

    def test_the_nearness_floor_grows_with_the_body(self):
        # 0.1% of a 48000-px body is 48 px, so 40 px of foil within reach is still litter
        # on a big scan while a 60-px piece at the same reach is a part. Both islands clear
        # the body by three rows: the 3x3 closing bridges anything narrower, and an island
        # the closing welds to the body is not an island and decides nothing.
        mask = np.zeros((300, 400), dtype=bool)
        mask[50:250, 50:290] = True      # 48000 px body
        mask[43:47, 100:110] = True      # 40 px, lowest row 4 px above the body
        mask[42:47, 200:212] = True      # 60 px, the same reach
        kept = MOD.clean_mask(mask, keep_boxes=[[60.0, 60.0, 280.0, 240.0]])
        self.assertFalse(kept[45, 105])
        self.assertTrue(kept[45, 205])

    def test_a_lake_closes_and_an_island_inside_the_box_survives(self):
        # A hole is not a component, so it cannot show the box rule at work: this
        # fixture carries both, and the lake has to close either way.
        mask = np.zeros((60, 60), dtype=bool)
        mask[10:50, 10:50] = True        # 1600 px body
        mask[20:24, 20:24] = False       # a 16 px interior lake: under 5%, so closed
        mask[2:6, 26:32] = True          # 24 px island, 5 px clear of the body
        box = [[2.0, 2.0, 58.0, 58.0]]
        self.assertTrue(MOD.clean_mask(mask, keep_boxes=box)[21, 21])
        self.assertTrue(MOD.clean_mask(mask, keep_boxes=box)[3, 28])
        self.assertTrue(MOD.clean_mask(mask)[21, 21])
        self.assertFalse(MOD.clean_mask(mask)[3, 28])

    def test_a_fragment_far_from_the_creature_is_dropped_whatever_its_size(self):
        # A body, a part four rows clear of it, and a piece of the print below the painting
        # big enough to clear the area floor on its own: the attached-part rescue reaches a
        # limb, not a text line, so the run that knows its boxes says how far a part may be.
        mask = np.zeros((200, 200), dtype=bool)
        mask[80:160, 60:140] = True     # 6400 px body
        mask[70:76, 100:110] = True     # 60 px, four rows clear: an ear the closing leaves apart
        mask[10:30, 30:70] = True       # 800 px, fifty rows clear: the rules text
        box = [[48.0, 48.0, 152.0, 152.0]]
        kept = MOD.clean_mask(mask, keep_boxes=box)
        self.assertTrue(kept[73, 102])
        self.assertFalse(kept[20, 50])
        # With no box in the run the size rule is all there is, which is the rule every mask
        # now on the CDN was cleaned by: the same piece survives, and so does a second animal.
        self.assertTrue(MOD.clean_mask(mask)[20, 50])
        self.assertTrue(MOD.clean_mask(mask)[73, 102])


class GroundingDefaultsTest(unittest.TestCase):
    def test_the_grounding_job_writes_where_the_builder_looks(self):
        # S11: the habit the document teaches is "ground, then build" with no paths, and
        # a resume file under /tmp can be evicted between the two runs.
        self.assertEqual(QWEN.JSONL, MOD.JSONL)
        self.assertNotIn("tmp", QWEN.JSONL.parts)


class OutputDirectoryTest(unittest.TestCase):
    def test_builder_refuses_to_rebuild_into_its_source(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with self.assertRaises(SystemExit):
                MOD.resolve_dirs(root, root / ".")
            # A run into a fresh directory is what the job always allowed.
            self.assertEqual(MOD.resolve_dirs(root, root / "next"), (root, root / "next"))


class PictureRectsTest(unittest.TestCase):
    """What the measured picture windows say, for a version several cards share."""

    WINDOW = {"x": 100.0, "y": 200.0, "w": 800.0, "h": 500.0}

    def record(self, left=100.0, bottom=700.0, **over):
        record = {
            "ct_id": "1", "version": "v1", "layout": "bleed", "usable": True,
            "rect": {"x": left, "y": 200.0, "w": 900.0 - left, "h": bottom - 200.0},
        }
        record.update(over)
        return record

    def read(self, records, cards=None, scans=None):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "rects.jsonl"
            path.write_text("".join(json.dumps(record) + "\n" for record in records))
            known = None
            if cards is not None:
                known = Path(tmp) / "cards.csv"
                lines = [",".join([str(value) for value in (*card, "")[:4]]) for card in cards]
                known.write_text(
                    "ct_id,version,layout,image\n" + "".join(line + "\n" for line in lines)
                )
            return MOD.picture_rects(path, MOD.load_cards(known), scans)

    def on_card(self, ct_id, image=""):
        """The scan a version's grounding row says its mask was drawn on, as a row writes it.

        A row quotes ``ct_id`` and gives ``image_key`` as a bare file, so the join has to survive
        a record that writes the number unquoted and the path of the file it measured.
        """
        return MOD.row_scans([{"version": "v1", "ct_id": ct_id, "image_key": image}])

    def test_cards_that_agree_answer_with_the_middle_of_their_windows(self):
        rects, summary = self.read([self.record(), self.record(left=105.0)])
        self.assertEqual(rects["v1"]["rect"], [102.5, 200.0, 900.0, 700.0])
        self.assertTrue(rects["v1"]["full_art"])
        self.assertEqual(
            (summary["usable"], summary["windowed"], summary["by_agreement"],
             summary["by_scan"], summary["not_clipped"]),
            (2, 1, 1, 0, 0),
        )
        # One loosely measured card is outvoted rather than pulled into the cut by the middle.
        rects, _ = self.read([self.record(), self.record(left=119.0), self.record(left=119.0)])
        self.assertEqual(rects["v1"]["rect"], [119.0, 200.0, 900.0, 700.0])

    def test_edges_spread_wider_than_the_slack_answer_with_nothing(self):
        # Forty thousandths of a scan is about one printed text line: two printings further apart
        # than that were not measured on one frame, and the middle of their answers is a window
        # neither card has.
        self.assertIn("v1", self.read([self.record(), self.record(left=140.0)])[0])
        rects, summary = self.read([self.record(), self.record(left=141.0)])
        self.assertNotIn("v1", rects)
        self.assertEqual((summary["by_agreement"], summary["not_clipped"]), (0, 1))

    def test_the_scan_the_grounding_row_names_beats_a_version_that_disagrees(self):
        # Printings are different scans of one painting, so a version's records can be spread past
        # the slack and still leave one measurement made on the very frame this silhouette was drawn
        # on. That record is the answer: the mask is registered to it, not to the middle of its
        # siblings. The name is all that has to meet -- a path, an extension or a case difference
        # on either side is the same scan.
        apart = [
            self.record(ct_id="9", left=100.0, scan_file="objects/SCAN-A.png"),
            self.record(ct_id="10", left=700.0, scan_file="scan-c.jpg"),
            self.record(ct_id="11", left=800.0, scan_file="scan-d.jpg"),
        ]
        rects, summary = self.read(apart, scans=self.on_card("", "left/scan-a.jpeg"))
        self.assertEqual(rects["v1"]["rect"], [100.0, 200.0, 900.0, 700.0])
        self.assertEqual((summary["by_scan"], summary["by_agreement"], summary["not_clipped"]), (1, 0, 0))

    def test_the_named_scan_decides_whether_the_cut_runs_at_all(self):
        # Where the text sits is a property of the frame the mask lives in, so the record the scan
        # names answers that too: a version of window cards whose own printing is full-art is cut,
        # and the other way round is left whole whatever its siblings measured.
        records = [
            self.record(ct_id="9", layout="bleed", scan_file="scan-a.jpg"),
            self.record(ct_id="10", layout="halfart", scan_file="scan-b.jpg"),
        ]
        rects = self.read(records, scans=self.on_card("", "scan-a"))[0]
        self.assertTrue(rects["v1"]["full_art"])
        self.assertIsNotNone(CLEAN.clip_rect(rects, "v1"))
        rects = self.read(records, scans=self.on_card("", "scan-b"))[0]
        self.assertFalse(rects["v1"]["full_art"])
        self.assertIsNone(CLEAN.clip_rect(rects, "v1"))
        # Without a scan to read, a version's cards answer together, full-art if any of them is.
        rects = self.read(records)[0]
        self.assertTrue(rects["v1"]["full_art"])

    def test_a_scan_no_record_was_measured_on_falls_back_to_the_middle(self):
        rects, summary = self.read(
            [self.record(), self.record(ct_id="2", scan_file="scan-b.jpg")],
            scans=self.on_card("77", "scan-c.jpg"),
        )
        self.assertEqual(rects["v1"]["rect"], [100.0, 200.0, 900.0, 700.0])
        self.assertEqual((summary["by_scan"], summary["by_agreement"]), (0, 1))

    def test_the_rows_card_number_meets_a_record_that_writes_it_as_a_number(self):
        # A grounding row quotes its ct_id and names a bare file, a rectangle record writes the same
        # card unquoted and gives its scan as a full path, and nothing about the two agrees as text.
        # Read as the same card, that record is the window -- even where the version's other printings
        # are spread past any slack, which is the case a median could only answer wrongly for.
        records = [
            self.record(
                ct_id=999001, left=700.0, layout="halfart",
                scan_file="/scans/999001_venusaur-snivy-gx-full-v4.jpg",
            ),
            {
                "ct_id": 999002, "version": "v1", "usable": True,
                "scan_file": "/scans/999002_venusaur-snivy-gx-full-v4.jpg",
                "rect": {"x": 100.0, "y": 200.0, "w": 800.0, "h": 500.0},
            },
            self.record(ct_id=999003, left=800.0, layout="halfart", scan_file=None),
        ]
        rects, summary = self.read(
            records,
            cards=[("999002", "v1", "bleed", "/scans/999002_venusaur-snivy-gx-full-v4.jpg")],
            scans=MOD.row_scans([
                {
                    "version": "v1", "card_id": "225724", "ct_id": "999002",
                    "image_key": "999002_venusaur-snivy-gx-full-v4.jpg",
                },
                {"version": "v2", "ct_id": "999004", "image_key": "other.jpg"},
            ]),
        )
        self.assertEqual(rects["v1"]["rect"], [100.0, 200.0, 900.0, 700.0])
        self.assertTrue(rects["v1"]["full_art"])     # its own record is the full-art one
        self.assertEqual(
            (summary["records"], summary["usable"], summary["by_scan"]), (3, 3, 1)
        )
        # The other two printings are spread past any slack, so a version that was not placed by its
        # card could only have been written whole: the median of these three is not this answer.
        self.assertEqual((summary["by_agreement"], summary["not_clipped"]), (0, 0))

    def test_the_card_list_names_the_record_when_neither_the_number_nor_the_path_does(self):
        # A measurement can lose its path, and a row can name a card the file numbers differently, and
        # still be the very card: the leftover list is the one file that says which card of this
        # version a scan belongs to, and the record of that card is the window.
        records = [
            self.record(ct_id=999002.0, left=700.0),      # measured on a card the row never names
            self.record(ct_id=112862, left=100.0, scan_file=None),
        ]
        rects, summary = self.read(
            records,
            cards=[
                ("112862", "v1", "bleed", "/scans/112862_Venusaur-Snivy-GX-Full-V4.JPG"),
                ("999002", "v1", "bleed", "other.jpg"),
            ],
            scans=MOD.row_scans([{"version": "v1", "image_key": "112862_venusaur-snivy-gx-full-v4.jpg"}]),
        )
        self.assertEqual(rects["v1"]["rect"], [100.0, 200.0, 900.0, 700.0])
        self.assertEqual((summary["by_scan"], summary["by_agreement"], summary["not_clipped"]), (1, 0, 0))

    def test_a_scan_is_named_by_its_file_and_a_row_without_one_says_nothing(self):
        self.assertEqual(
            MOD.row_scans([
                {"version": "v1", "ct_id": 1260, "image_key": "1260_Base.jpg"},
                {"version": "v2"}, {},
            ]),
            {"v1": {"ct_id": "1260", "image_key": "1260_Base.jpg"}},
        )
        self.assertEqual(MOD.scan_key("objects/1260_Base Alakazam.JPG"), "1260_base alakazam")
        self.assertEqual(MOD.scan_key(None), "")
        self.assertEqual(MOD.ct_key("112862.0"), "112862.0")   # a string is read as it was written
        self.assertEqual(MOD.ct_key(112862), "112862")
        self.assertEqual(MOD.ct_key(None), "")

    def test_the_card_list_names_the_version_and_the_layout_a_record_omits(self):
        rects, summary = self.read(
            [{"ct_id": "77", "usable": True, "rect": dict(self.WINDOW)}],
            cards=[("77", "v-fullart", "Bleed")],
        )
        self.assertEqual(summary["no_version"], 0)
        self.assertEqual(rects["v-fullart"]["rect"], [100.0, 200.0, 900.0, 700.0])
        self.assertTrue(rects["v-fullart"]["full_art"])
        # A number the list has no row for is a window nobody asked to have cut.
        self.assertEqual(self.read([{"ct_id": "78", "usable": True, "rect": dict(self.WINDOW)}])[1]["no_version"], 1)

    def test_a_window_card_is_measured_but_not_cut(self):
        # An Amazing Rare prints its text outside the painting already: the silhouette that
        # square-cuts its background is still worth naming, but a cut would only shave it.
        rects, _ = self.read([self.record(layout="halfart")])
        self.assertFalse(rects["v1"]["full_art"])
        self.assertIsNone(CLEAN.clip_rect(rects, "v1"))

    def test_a_record_that_was_not_measured_or_is_not_a_box_says_nothing(self):
        silent = (
            {"usable": False},
            {"rect": {"x": 100.0, "y": 200.0, "w": 0.0, "h": 500.0}},        # no window at all
            {"rect": {"x": 100.0, "y": 200.0, "h": 500.0}},                  # a width nobody read
            {"rect": {"x": -40.0, "y": 200.0, "w": 940.0, "h": 500.0}},       # off the card
            {"rect": {"x": 100.0, "y": 200.0, "w": 940.0, "h": 500.0}},       # past the other edge
        )
        for over in silent:
            with self.subTest(**over):
                rects, summary = self.read([self.record(**over)])
                self.assertEqual((rects, summary["records"], summary["usable"]), ({}, 1, 0))

    def test_no_file_of_them_answers_that_nothing_is_cut(self):
        self.assertEqual(
            MOD.picture_rects(None),
            ({}, {"records": 0, "usable": 0, "windowed": 0, "by_scan": 0, "by_agreement": 0,
                  "not_clipped": 0, "no_version": 0}),
        )

    def test_thousandths_become_the_window_the_cut_runs_on(self):
        # The 200x200 fixture, and a measurement whose box is upside down or off the card:
        # a window clamped to nothing would erase a silhouette, so it keeps one row and column.
        self.assertEqual(MOD.rect_pixels([0.0, 100.0, 1000.0, 500.0], SIDE, SIDE), [0, 20, 200, 100])
        self.assertEqual(MOD.rect_pixels([900.0, 700.0, 100.0, 200.0], SIDE, SIDE), [20, 40, 180, 140])
        self.assertEqual(MOD.rect_pixels([1000.0, 1000.0, 1000.0, 1000.0], SIDE, SIDE), [199, 199, 200, 200])


# --- the retro-cleaner, which reads a directory of already-built masks ---

SIDE = 200
# The grounding box in 0..1000 card coordinates: pixels (50, 50) to (150, 150).
CARD_BOX = [250, 250, 750, 750]
GEOMETRY = (MOD.BOX_PAD_FRACTION, MOD.BOX_MERGE_GAP_IMAGE_FRACTION)


def clean_job(source, out, name, figures, rect=None, margin=0.0, clip_only=False):
    """One worker's job tuple: what a pool carries, and so what a single mask needs."""
    return (source, out, name, figures, *GEOMETRY, rect, margin, clip_only)


def card_row(
    version: str, boxes: list[list[int]], ct_id="1", image: str | None = None
) -> dict:
    """One grounding row, with the fields `qwen-artwork-figures.py` writes for it.

    The row carries its own `union_box` next to the figures, as every real row does, and for
    a row that grounded a card thumbnail beside a creature that union is wider than the
    creature. The cleaner must prompt from the figures, not from it.
    """
    figures = [{"label": f"figure {index}", "box": list(box)} for index, box in enumerate(boxes)]
    return {
        "version": version,
        "card_id": 1,
        "ct_id": str(ct_id),
        "name": "Drifloon",
        "image_key": image or f"{version}.jpg",
        "model": QWEN.MODEL,
        "coordinate_space": "full_card_1000",
        "figures": figures,
        "union_box": QWEN.union_box(figures),
        "s": 1.4,
    }


CARD_ROW = card_row("v1", [CARD_BOX])


def silhouette():
    mask = np.zeros((SIDE, SIDE), dtype=bool)
    mask[90:140, 80:130] = True     # 2500 px body
    mask[60:65, 100:106] = True     # 30 px part, 26 px away, inside the padded box
    mask[180:185, 30:36] = True     # 30 px of litter, outside the box
    return mask


def printed_full_art():
    """A full-art silhouette that lifted the attack line printed under the creature."""
    mask = np.zeros((SIDE, SIDE), dtype=bool)
    mask[40:105, 60:140] = True     # 5200 px body, running past the bottom of the picture
    mask[93:98, 24:30] = True       # 30 px flake: kept by the print 4 px below it, not by the body
    mask[101:131, 24:54] = True     # 900 px of printed text, below the picture, inside a prompt box
    return mask


# The body and the painted object under it that the grounding still asked for.
PRINT_ROW = card_row("v-print", [CARD_BOX, [120, 505, 270, 655]])


def served_with_torn_band():
    """A mask as the site serves it, where the cut is what separates the printed band.

    The band touches the body only below the picture's bottom, so in the served mask they are one
    piece, and after a cut raised off that bottom the one row of print it leaves above nothing is an
    island of its own. The flame beside the body was already detached there, which is the
    flowers-under-a-Squirtle case: the earlier build chose to keep it, and this run is not the one that
    gets to change its mind.
    """
    alpha = np.zeros((SIDE, SIDE), dtype=np.uint8)
    alpha[40:105, 60:140] = 255     # the body, running past the bottom of the picture
    alpha[96:105, 20:56] = 255      # the print: its rows 96 and 97 are inside the window
    alpha[98:105, 56:60] = 255      # the join under the cut: all the print touched the body by
    alpha[60:66, 150:156] = 255     # 36 px this mask already kept as its own piece
    return alpha


class KeepBoxesTest(unittest.TestCase):
    def test_the_cleaner_computes_the_builders_prompt_boxes(self):
        # S5: retro-cleaning has to read the same rectangles the build prompted with, so
        # it hands the row's figures to the builder's own function rather than a copy of
        # its arithmetic -- which means the same argument, figures, not bare boxes.
        boxes = CLEAN.keep_boxes(MOD, CARD_ROW["figures"], SIDE, SIDE, *GEOMETRY)
        self.assertEqual(boxes, MOD.prompt_boxes(CARD_ROW["figures"], SIDE, SIDE, *GEOMETRY))
        # One box per prompt: ``prompt_boxes`` answers with a list of rectangles, so every
        # coordinate is rounded on its own, and the rectangle is the grounded box grown by
        # the pad the build resolves (2% of the span, floor 1.2% of 200 = 2.4 px, cap 15%).
        self.assertEqual(
            [[round(value, 3) for value in box] for box in boxes],
            [[47.6, 47.6, 152.4, 152.4]],
        )

    def test_a_run_without_the_flag_gets_no_boxes(self):
        self.assertIsNone(CLEAN.keep_boxes(MOD, [], SIDE, SIDE, *GEOMETRY))
        self.assertIsNone(CLEAN.keep_boxes(MOD, None, SIDE, SIDE, 0.0, 0.0))

    def test_boxes_are_taken_from_the_grounding_rows(self):
        # Read through the builder, so a retro-clean gets what a build prompted with: the
        # card's evolution thumbnail and the repeated box are already gone, and a row with
        # nothing grounded on it is not a key at all. The kept box comes from the figures,
        # not from the row's own ``union_box``, which here still spans the thumbnail.
        thumb = [75, 88, 170, 152]
        rows = [
            card_row("v1", [CARD_BOX]),
            card_row("v2", [thumb, CARD_BOX, CARD_BOX]),
            card_row("v3", []),
        ]
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "rows.jsonl"
            path.write_text("".join(json.dumps(row) + "\n" for row in rows))
            loaded = CLEAN.load_figures(MOD, path)
            self.assertEqual(
                {key: [figure["box"] for figure in figures] for key, figures in loaded.items()},
                {"v1": [CARD_BOX], "v2": [CARD_BOX]},
            )
            self.assertNotEqual(rows[1]["union_box"], CARD_BOX)
            self.assertEqual(CLEAN.load_figures(MOD, None), {})


class CleanRunTest(unittest.TestCase):
    # These runs clean in this process. The pool is not reachable from here: a pool worker
    # imports ``clean_one`` by module name, and a module read from a hyphenated file has no
    # importable name. What the pool carries is the job tuple, so that is what gets tested.

    def prepare(self, root, whole_creature=True, workers="1", rects=None, clip_only=False,
                margin=None, mask=None, alpha=None, rows=None, name="v1.webp"):
        """The two directories, the files in them, and the command line that cleans them.

        ``mask`` is what a build wrote and ``alpha`` what a served set holds, because a clip-only run
        reads greys it must hand on; ``rows`` is a version's own card, which is what picks the record
        out of a file of printings.
        """
        source = root / "in"
        source.mkdir(exist_ok=True)
        if alpha is not None:
            MOD.write_alpha(alpha, source / name)
        else:
            MOD.write_mask(mask if mask is not None else silhouette(), source / name)
        # Grounding rows are always supplied: the flag, not the data, opens the box rules.
        lines = rows if rows is not None else [CARD_ROW]
        (root / "rows.jsonl").write_text("".join(json.dumps(row) + "\n" for row in lines))
        argv = [
            "--src", str(source), "--out", str(root / "out"), "--workers", workers,
            "--jsonl", str(root / "rows.jsonl"),
        ] + (["--whole-creature"] if whole_creature else [])
        argv += ["--rects", str(rects)] if rects is not None else []
        if clip_only:
            argv.append("--clip-only")
        if margin is not None:
            argv += ["--clip-margin", str(margin)]
        return argv

    def read(self, root):
        with Image.open(root / "out" / "v1.webp") as image:
            return np.asarray(image.getchannel("A")) > 0

    def test_cleaning_keeps_the_part_the_prompt_asked_for(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.assertEqual(CLEAN.main(self.prepare(root)), 0)
            cleaned = self.read(root)
            self.assertTrue(cleaned[62, 102])
            self.assertFalse(cleaned[182, 32])

    def test_without_the_flag_both_islands_are_still_litter(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.assertEqual(CLEAN.main(self.prepare(root, whole_creature=False)), 0)
            cleaned = self.read(root)
            self.assertFalse(cleaned[62, 102])
            self.assertFalse(cleaned[182, 32])

    def test_the_job_carries_its_own_boxes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source = root / "in"
            source.mkdir()
            (root / "out").mkdir()
            MOD.write_mask(silhouette(), source / "v1.webp")
            name, ok = CLEAN.clean_one(clean_job(source, root / "out", "v1.webp", CARD_ROW["figures"]))
            self.assertEqual((name, ok), ("v1.webp", True))
            with Image.open(root / "out" / "v1.webp") as image:
                cleaned = np.asarray(image.getchannel("A")) > 0
            self.assertTrue(cleaned[62, 102])
            self.assertFalse(cleaned[182, 32])
            # The same job with no figures in it drops the part: what a worker cleans is
            # what its job carried, not what the run that started it happened to load.
            MOD.write_mask(silhouette(), source / "v2.webp")
            self.assertEqual(
                CLEAN.clean_one(clean_job(source, root / "out", "v2.webp", [])), ("v2.webp", True)
            )
            with Image.open(root / "out" / "v2.webp") as image:
                self.assertFalse((np.asarray(image.getchannel("A")) > 0)[62, 102])

    def test_a_mask_that_will_not_decode_fails_its_own_row(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source = root / "in"
            source.mkdir()
            (root / "out").mkdir()
            (source / "broken.webp").write_bytes(NOT_A_WEBP)
            self.assertEqual(
                CLEAN.clean_one(clean_job(source, root / "out", "broken.webp", CARD_ROW["figures"])),
                ("broken.webp", False),
            )
            self.assertFalse((root / "out" / "broken.webp").exists())
            # A whole directory is cleaned by the same job, so the readable masks survive
            # the unreadable one and the exit code is where the run says it was not clean.
            MOD.write_mask(silhouette(), source / "v1.webp")
            self.assertEqual(CLEAN.main(self.prepare(root)), 1)
            self.assertTrue((root / "out" / "v1.webp").is_file())

    def test_resuming_leaves_a_written_mask_alone(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.assertEqual(CLEAN.main(self.prepare(root)), 0)
            # A finished destination is never rebuilt, so an interrupted run can be
            # re-issued and a reviewed mask can be kept across one.
            MOD.write_mask(np.zeros((SIDE, SIDE), dtype=bool), root / "out" / "v1.webp")
            self.assertEqual(CLEAN.main(self.prepare(root)), 0)
            self.assertFalse(self.read(root).any())

    def test_cleaner_refuses_to_write_into_the_directory_it_reads(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with self.assertRaises(SystemExit) as caught:
                CLEAN.main(["--src", str(root), "--out", str(root)])
            self.assertIn("--src", str(caught.exception))

    def window(self, **over):
        record = {"ct_id": "1", "version": "v1", "layout": "bleed", "usable": True,
                  "rect": {"x": 0, "y": 100, "w": 1000, "h": 400}}
        record.update(over)
        return record

    def test_a_version_the_rectangles_say_nothing_about_is_written_the_plain_way(self):
        # A record that was not measured, a card whose painting is not full-art, and a file that
        # never names this version all end in the builder's own write, byte for byte what the
        # plain run wrote: the set a reader compares a clipped one against is the set the site
        # serves, not a re-encoded copy of it.
        for over in ({"usable": False}, {"layout": "halfart"}, {"version": "v-other"}):
            with self.subTest(**over), tempfile.TemporaryDirectory() as plain, \
                    tempfile.TemporaryDirectory() as cut:
                first, second = Path(plain), Path(cut)
                rects = second / "rects.jsonl"
                rects.write_text(json.dumps(self.window(**over)) + "\n")
                with contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(CLEAN.main(self.prepare(first)), 0)
                    out = io.StringIO()
                    with contextlib.redirect_stdout(out):
                        self.assertEqual(CLEAN.main(self.prepare(second, rects=rects)), 0)
                self.assertEqual(
                    (second / "out" / "v1.webp").read_bytes(), (first / "out" / "v1.webp").read_bytes()
                )
                self.assertIn("clipped to the picture: 0; written whole: 1", out.getvalue())

    def test_printings_that_disagree_and_name_no_scan_leave_the_mask_whole(self):
        # Two prints of the same artwork start their text line more than a printed line apart, and a
        # row that names neither measurement says nothing about which one a mask was drawn on. A cut
        # placed by the middle of two answers that far apart is wrong on both, so the run writes the
        # mask unchanged and counts the version under ``not_clipped=``.
        with tempfile.TemporaryDirectory() as plain, tempfile.TemporaryDirectory() as cut:
            first, second = Path(plain), Path(cut)
            rects = second / "rects.jsonl"
            apart = {"ct_id": "10", "version": "v1", "layout": "bleed", "usable": True,
                     "rect": {"x": 0, "y": 200, "w": 1000, "h": 400}}
            rects.write_text(
                json.dumps(self.window(ct_id="9")) + "\n" + json.dumps(apart) + "\n"
            )
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(CLEAN.main(self.prepare(first)), 0)
                out = io.StringIO()
                with contextlib.redirect_stdout(out):
                    self.assertEqual(CLEAN.main(self.prepare(second, rects=rects)), 0)
            self.assertIn("windowed=0 by_scan=0 by_agreement=0 not_clipped=1", out.getvalue())
            self.assertIn("clipped to the picture: 0; written whole: 1", out.getvalue())
            self.assertEqual(
                (second / "out" / "v1.webp").read_bytes(), (first / "out" / "v1.webp").read_bytes()
            )

    def test_the_record_of_the_scan_the_row_names_is_cut_even_as_the_others_disagree(self):
        # Printings measured on different frames disagree by more than a printed line, and the grounding
        # row says which frame this mask was drawn on -- by a bare name against a path in another case.
        # That one record is the cut, so the version is placed after all and the count says it was
        # placed by its own scan rather than by an average of its siblings.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rects = root / "rects.jsonl"
            other = {"ct_id": "10", "version": "v1", "layout": "bleed", "usable": True,
                     "rect": {"x": 0, "y": 200, "w": 1000, "h": 400}, "scan_file": "another.jpg"}
            rects.write_text(
                json.dumps(self.window(ct_id="9", scan_file="objects/v1.JPG")) + "\n"
                + json.dumps(other) + "\n"
            )
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(
                    CLEAN.main(
                        self.prepare(
                            root, rects=rects,
                            rows=[card_row("v1", [CARD_BOX], ct_id="77", image="v1.jpg")],
                        )
                    ),
                    0,
                )
            self.assertIn("windowed=1 by_scan=1 by_agreement=0 not_clipped=0", out.getvalue())
            self.assertIn("clipped to the picture: 1; written whole: 0", out.getvalue())
            # That record ends at pixel row 100 and the default margin lifts the cut to 98, so the
            # body is opaque to 95, faded over the two lifted rows, and gone from 97: the rows it
            # loses are the ones the frame's bottom hid, which no median of its siblings would have.
            alpha = self.alpha(root / "out")
            self.assertEqual(int(alpha[95, 100]), 255)
            self.assertTrue(0 < int(alpha[96, 100]) < 255)
            self.assertEqual(int(alpha[97, 100]), 0)
            self.assertEqual(int(alpha[99, 100]), 0)

    def test_the_cut_takes_the_print_and_the_piece_that_print_held(self):
        # A full-art silhouette that carried an attack line: the line is below the picture, and
        # a 30-px flake above it survived the clean only because the line was near it.
        with tempfile.TemporaryDirectory() as plain, tempfile.TemporaryDirectory() as cut:
            rects = Path(cut) / "rects.jsonl"
            rects.write_text(json.dumps(self.window(version="v-print")) + "\n")
            served = {"rows": [PRINT_ROW], "mask": printed_full_art(), "name": "v-print.webp"}
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(CLEAN.main(self.prepare(Path(plain), **served)), 0)
                self.assertEqual(CLEAN.main(self.prepare(Path(cut), rects=rects, **served)), 0)
            whole = self.alpha(Path(plain) / "out", "v-print.webp")
            clipped = self.alpha(Path(cut) / "out", "v-print.webp")
            self.assertTrue(whole[95, 26])             # the flake, held up by the print below it
            self.assertGreater(int(whole[110, 40]), 0)  # and the print itself
            self.assertFalse(clipped[95, 26])          # both gone: the second clean sees one body
            self.assertEqual(int(clipped[110, 40]), 0)
            self.assertEqual(int(clipped[60, 100]), 255)   # the creature keeps its alpha
            self.assertEqual(int(clipped[95, 100]), 255)   # up to the row above the raised bottom
            self.assertTrue(0 < int(clipped[96, 100]) < 255)
            self.assertTrue(int(clipped[97, 100]) < int(clipped[96, 100]))
            self.assertEqual(int(clipped[98, 100]), 0)     # twelve thousandths above the frame's edge

    def test_a_figure_that_reaches_the_name_bar_fades_at_its_top(self):
        # The bar and the HP are printed over the top of a bleed painting just as the attack rows are
        # printed under its bottom, and the trial sheet showed a hard straight line across every ear
        # that reached into it. The same margin moves that end too, and the rows it moved are the rows
        # the cut eases through, so the bar comes off the silhouette without a line drawn over it.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rects = root / "rects.jsonl"
            rects.write_text(json.dumps(self.window(version="v-print")) + "\n")
            head = np.zeros((SIDE, SIDE), dtype=np.uint8)
            head[10:120, 60:140] = 255      # from the name bar down past the frame's own bottom
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(
                    CLEAN.main(self.prepare(
                        root, rects=rects, rows=[PRINT_ROW], alpha=head, name="v-print.webp",
                    )),
                    0,
                )
            alpha = self.alpha(root / "out", "v-print.webp")
            self.assertEqual(int(alpha[15, 100]), 0)       # the bar's print, above the frame
            self.assertEqual(int(alpha[21, 100]), 0)       # the two rows the margin moved away
            self.assertEqual(int(alpha[22, 100]), 0)       # the first row inside the window is empty
            self.assertTrue(0 < int(alpha[23, 100]) < 255)  # and it eases in over them
            self.assertEqual(int(alpha[24, 100]), 255)     # the head keeps its alpha below the fade
            self.assertEqual(int(alpha[95, 100]), 255)     # the bottom is the fade it already was
            self.assertTrue(0 < int(alpha[96, 100]) < 255)
            self.assertEqual(int(alpha[97, 100]), 0)

    def torn(self, root, margin=None):
        """One clip-only run over a served mask that has a window, and what it wrote to stdout."""
        root = Path(root)
        rects = root / "rects.jsonl"
        rects.write_text(json.dumps(self.window(version="v-print")) + "\n")
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(
                CLEAN.main(
                    self.prepare(
                        root, rects=rects, clip_only=True, margin=margin,
                        alpha=served_with_torn_band(), rows=[PRINT_ROW], name="v-print.webp",
                    )
                ),
                0,
            )
        return out

    def test_a_clip_only_run_changes_a_placed_mask_only_outside_its_window(self):
        # The served mask is the answer an earlier build gave to a different question, so inside the
        # painting every alpha value is copied through: a part it kept detached stays detached, and
        # what changes is the print below the raised bottom, the fade above it, and the strip that
        # only this cut separated from the body.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            counted = self.torn(root)
            self.assertIn("clip only: no clean-up", counted.getvalue())
            self.assertIn("clipped to the picture: 1; written whole: 0", counted.getvalue())
            before = self.alpha(root / "in", "v-print.webp")
            after = self.alpha(root / "out", "v-print.webp")
            self.assertTrue(np.array_equal(after[20:96], before[20:96]))
            self.assertFalse(bool(after[:20].any()) or bool(after[98:].any()))
            self.assertEqual(int(after[95, 100]), 255)     # the creature's own last row is whole
            self.assertTrue(0 < int(after[96, 100]) < 255)  # the two lifted rows fade, they do not stop
            self.assertEqual(int(after[97, 100]), 0)
            self.assertEqual(int(after[62, 152]), 255)    # kept by the earlier build, kept here
            self.assertEqual(int(after[102, 30]), 0)      # the print under the picture
            self.assertEqual(int(after[96, 30]), 0)       # the two rows of it this cut tore off

    def test_the_default_margin_cuts_above_the_line_that_is_printed_last(self):
        # A card's last printed line starts inside the painting's frame, so the cut runs twelve
        # thousandths higher than the rectangle and fades over exactly the rows it lifted -- which is
        # why the creature's last kept row is opaque. Only --clip-margin 0 cuts the frame's own edge,
        # and that cut is hard: its last row is the creature, and a ramp there takes its feet off.
        with tempfile.TemporaryDirectory() as high, tempfile.TemporaryDirectory() as flat:
            self.torn(Path(high))
            self.torn(Path(flat), margin=0)
            raised = self.alpha(Path(high) / "out", "v-print.webp")
            edge = self.alpha(Path(flat) / "out", "v-print.webp")
            self.assertEqual(int(raised[95, 100]), 255)
            self.assertTrue(0 < int(raised[96, 100]) < 255)
            self.assertEqual(int(raised[97, 100]), 0)
            self.assertEqual(int(raised[98, 100]), 0)
            self.assertEqual(int(edge[95, 100]), 255)
            self.assertEqual(int(edge[99, 100]), 255)     # nothing of it faded at all
            self.assertEqual(int(edge[100, 100]), 0)

    def test_a_row_naming_its_card_places_the_record_of_that_card(self):
        # A row quotes its ct_id as text and names a bare file, while a record writes the number and a
        # full path, so the two never looked alike as strings and a whole set came out uncut. Read as
        # the same card, the version's own record answers even where its siblings are spread past any
        # slack, and the cut runs on that measurement and the fade that belongs to it.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rects = root / "rects.jsonl"
            rects.write_text("".join(json.dumps(record) + "\n" for record in [
                {"ct_id": 999002, "version": "v1", "layout": "bleed", "usable": True,
                 "scan_file": "/scans/999002_v1.jpg",
                 "rect": {"x": 0, "y": 100, "w": 1000, "h": 400}},
                {"ct_id": 999003, "version": "v1", "layout": "bleed", "usable": True,
                 "scan_file": "/scans/999003_v1.jpg",
                 "rect": {"x": 0, "y": 400, "w": 1000, "h": 400}},
            ]))
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(
                    CLEAN.main(self.prepare(
                        root,
                        rects=rects,
                        rows=[card_row("v1", [CARD_BOX], ct_id="999002", image="999002_v1.jpg")],
                    )),
                    0,
                )
            self.assertIn("windowed=1 by_scan=1 by_agreement=0 not_clipped=0", out.getvalue())
            self.assertIn("clipped to the picture: 1; written whole: 0", out.getvalue())
            alpha = self.alpha(root / "out")
            # Card 999002's picture ends at pixel row 100 and the margin lifts the cut to 98; the
            # sibling's window would have kept the body down to row 160, and the middle of two
            # answers that far apart would have kept a window that fits neither printing.
            self.assertEqual(int(alpha[95, 100]), 255)
            self.assertTrue(0 < int(alpha[96, 100]) < 255)
            self.assertEqual(int(alpha[97, 100]), 0)
            self.assertEqual(int(alpha[104, 100]), 0)     # the body's last rows went with the frame

    def test_a_window_that_reaches_the_cards_bottom_lifts_nothing(self):
        # The margin clears a printed line that sits under the picture. Where the painting runs to the
        # card's own bottom there is no line under it, and lifting there would fade the creature's feet
        # for nothing, so the margin is read as none and the mask keeps its last row opaque.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source = root / "in"
            source.mkdir()
            (root / "out").mkdir()
            MOD.write_mask(silhouette(), source / "v1.webp")
            self.assertEqual(
                CLEAN.clean_one(
                    clean_job(
                        source, root / "out", "v1.webp", CARD_ROW["figures"],
                        rect=[0.0, 0.0, 1000.0, 1000.0], margin=CLEAN.CLIP_MARGIN_THOUSANDTHS,
                    )
                ),
                ("v1.webp", True),
            )
            alpha = self.alpha(root / "out")
            self.assertEqual(int(alpha[138, 100]), 255)  # a lifted fade would have halved this row
            self.assertEqual(int(alpha[139, 100]), 255)  # and emptied this one, the body's own bottom
            self.assertEqual(int(alpha[140, 100]), 0)    # nothing of the mask reaches past the body

    def test_a_window_that_starts_at_the_cards_top_lifts_nothing_there(self):
        # The same rule read upwards, and a window that shows both: where a frame's top is the card's
        # top nothing is printed above it, so that end keeps its alpha whole while the bottom still
        # moves by the margin and fades over the two rows it moved.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source = root / "in"
            source.mkdir()
            (root / "out").mkdir()
            head = np.zeros((SIDE, SIDE), dtype=np.uint8)
            head[0:130, 60:140] = 255      # a creature whose head is at the card's own top edge
            MOD.write_alpha(head, source / "v1.webp")
            self.assertEqual(
                CLEAN.clean_one(
                    clean_job(
                        source, root / "out", "v1.webp", CARD_ROW["figures"],
                        rect=[0.0, 0.0, 1000.0, 600.0], margin=CLEAN.CLIP_MARGIN_THOUSANDTHS,
                        clip_only=True,
                    )
                ),
                ("v1.webp", True),
            )
            alpha = self.alpha(root / "out")
            self.assertEqual(int(alpha[0, 100]), 255)   # a moved top would have emptied this row
            self.assertEqual(int(alpha[1, 100]), 255)   # and this one, being above the frame's top
            self.assertEqual(int(alpha[115, 100]), 255)  # the body down to the row above the fade
            self.assertTrue(0 < int(alpha[116, 100]) < 255)   # the two rows the bottom moved, easing
            self.assertEqual(int(alpha[117, 100]), 0)         # the last row inside the window
            self.assertEqual(int(alpha[118, 100]), 0)         # twelve thousandths above the frame's edge

    def test_a_rectangle_that_is_the_whole_card_is_refused_before_anything_is_written(self):
        # A scanner that found no frame answers with the card itself. Cutting to that takes nothing
        # off the print and fades the creature's feet, and a run that reports it clipped a set nobody
        # measured is worse than one that stops -- so it stops, and names the card it could not use.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rects = root / "rects.jsonl"
            rects.write_text("".join(json.dumps(record) + "\n" for record in [
                self.window(ct_id="9"),
                self.window(ct_id="999002", rect={"x": 0, "y": 0, "w": 1000, "h": 1000}),
            ]))
            err = io.StringIO()
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(err):
                CLEAN.main(self.prepare(root, rects=rects, clip_only=True))
            self.assertIn("whole card", err.getvalue())
            self.assertIn("cuts away the whole figure", err.getvalue())
            self.assertIn("999002", err.getvalue())
            self.assertFalse((root / "out").exists())

    def test_a_clip_only_run_copies_the_masks_it_has_no_window_for(self):
        # Re-cleaning the served set is what moved a framed Squirtle's flowers and fattened a
        # Pikachu, so a clip-only run touches a mask it cannot place no further than copying its
        # bytes: the window card, the unmeasured card and the version the file never names all come
        # back the file they went in as, litter and all.
        for over in ({"usable": False}, {"layout": "halfart"}, {"version": "v-other"}):
            with self.subTest(**over), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                rects = root / "rects.jsonl"
                rects.write_text(json.dumps(self.window(**over)) + "\n")
                out = io.StringIO()
                with contextlib.redirect_stdout(out):
                    self.assertEqual(CLEAN.main(self.prepare(root, rects=rects, clip_only=True)), 0)
                self.assertIn("clipped to the picture: 0; written whole: 1", out.getvalue())
                self.assertEqual(
                    (root / "out" / "v1.webp").read_bytes(), (root / "in" / "v1.webp").read_bytes()
                )
                self.assertTrue(self.read(root)[182, 32])   # the clean rules never ran

    def alpha(self, directory, name="v1.webp"):
        with Image.open(directory / name) as image:
            return np.asarray(image.getchannel("A"))

    def test_a_cut_needs_a_file_of_rectangles_and_a_directory_of_its_own(self):
        # A clipped set is compared against the served one before it replaces anything, so the
        # destination is never the one the site reads. And a --cards list without --rects is a
        # version list nobody asked to cut, which is a mistyped command, not a run -- as is
        # --clip-only with no window to cut to, which would only be a copy of the directory.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            argv = self.prepare(root)
            rects, cards = root / "rects.jsonl", root / "cards.csv"
            rects.write_text("")
            cards.write_text("ct_id,version,layout\n")
            for extra, needle in (
                (["--src", str(root / "in"), "--rects", str(rects)], "--rects needs --out"),
                ([*argv, "--cards", str(cards)], "--cards is the version list of --rects"),
                ([*argv, "--clip-only"], "--clip-only needs --rects"),
                ([*argv, "--rects", str(root / "nowhere.jsonl")], "--rects is not a file"),
                ([*argv, "--rects", str(rects), "--cards", str(root / "nowhere.csv")],
                 "--cards is not a file"),
            ):
                err = io.StringIO()
                with self.subTest(needle=needle), self.assertRaises(SystemExit), \
                        contextlib.redirect_stderr(err):
                    CLEAN.main(extra)
                self.assertIn(needle, err.getvalue())


class CutTest(unittest.TestCase):
    """The geometry of the cut on an 8-bit alpha, apart from any file it would be written to."""

    def opaque(self):
        return np.full((200, 200), 255, dtype=np.uint8)

    def test_pixels_outside_the_window_go_transparent_and_inside_ones_are_kept(self):
        cut = CLEAN.hard_clip(self.opaque(), [20, 10, 180, 100])
        self.assertEqual(int(cut[50, 100]), 255)     # the painting
        self.assertEqual(int(cut[10, 100]), 255)     # its first row
        self.assertEqual(int(cut[9, 100]), 0)        # the name line above it
        self.assertEqual(int(cut[100, 100]), 0)      # the text line below: the edge is excluded
        self.assertEqual(int(cut[50, 19]), 0)        # and the same on the sides
        self.assertEqual(int(cut[50, 179]), 255)
        self.assertEqual(int(cut[50, 180]), 0)

    def test_the_cut_keeps_a_grey_part_as_grey_as_it_was(self):
        # The masks the builder wrote are binary, but the option reads an alpha channel, and a
        # soft edge a previous run chose is not the cut's business to harden.
        alpha = np.zeros((200, 200), dtype=np.uint8)
        alpha[50:80, 50:80] = 137
        cut = CLEAN.hard_clip(alpha, [40, 40, 60, 70])
        self.assertEqual(int(cut[55, 55]), 137)
        self.assertEqual(int(cut[69, 55]), 137)    # the last row the window keeps
        self.assertEqual(int(cut[75, 55]), 0)      # the same grey, below the picture
        self.assertEqual(int(cut[55, 75]), 0)      # and beside it

    def test_the_bottom_of_the_cut_fades_rather_than_stops(self):
        ramp = CLEAN.lift_rows(CLEAN.CLIP_MARGIN_THOUSANDTHS, 200)     # two rows on this scan
        self.assertEqual(ramp, 2)
        cut = CLEAN.clip_to_rect(self.opaque(), [0, 0, 200, 120], 0, ramp)
        values = [int(cut[row, 5]) for row in range(120 - ramp, 120)]
        self.assertTrue(all(value < 255 for value in values), values)
        self.assertEqual(values, sorted(values, reverse=True))
        self.assertGreater(values[0], 0)               # it eases, it does not halve and stop
        self.assertEqual(int(cut[120 - ramp - 1, 5]), 255)   # a row clear of the fade keeps its alpha
        self.assertEqual(int(cut[119, 5]), 0)          # the last row it reaches is the cut's own
        self.assertEqual(int(cut[120, 5]), 0)
        self.assertEqual(int(cut[150, 5]), 0)

    def test_the_top_of_the_cut_fades_the_same_way_upwards(self):
        # The name bar is printed over the top of a bleed painting, so a figure that reaches into it
        # carries the bar's letters and a cut there is the same fault as the one below, read upwards.
        ramp = CLEAN.lift_rows(CLEAN.CLIP_MARGIN_THOUSANDTHS, 200)
        cut = CLEAN.clip_to_rect(self.opaque(), [0, 20, 200, 120], ramp, 0)
        values = [int(cut[row, 5]) for row in range(20, 20 + ramp)]
        self.assertEqual(values, sorted(values))       # it rises away from the edge it was cut on
        self.assertEqual(values[0], 0)                 # the first row inside the window is empty
        self.assertGreater(values[-1], 0)              # and the row under it is only eased
        self.assertLess(values[-1], 255)
        self.assertEqual(int(cut[20 + ramp, 5]), 255)  # a row clear of the fade keeps its alpha
        self.assertEqual(int(cut[19, 5]), 0)           # above the window there is nothing to fade
        self.assertEqual(int(cut[119, 5]), 255)        # a bottom of none is a bottom that stays hard

    def test_the_ramp_reaches_only_the_columns_inside_the_window(self):
        cut = CLEAN.clip_to_rect(self.opaque(), [40, 10, 120, 120], 3, 3)
        self.assertEqual(int(cut[119, 20]), 0)         # left of the painting, above the cut too
        self.assertEqual(int(cut[119, 140]), 0)        # and right of it
        self.assertEqual(int(cut[116, 60]), 255)       # three rows is all the fade is
        self.assertTrue(0 < int(cut[117, 60]) < 255)
        self.assertEqual(int(cut[10, 60]), 0)          # the same three rows easing in at the top
        self.assertTrue(int(cut[11, 60]) < int(cut[12, 60]) < 255)
        self.assertEqual(int(cut[10, 20]), 0)          # and the sides of it, hard, being the card
        self.assertEqual(int(cut[10, 140]), 0)

    def test_the_margin_moves_the_lines_the_cut_and_the_fades_both_run_on(self):
        window = MOD.rect_pixels([0.0, 100.0, 1000.0, 500.0], SIDE, SIDE)
        self.assertEqual(window, [0, 20, 200, 100])
        self.assertEqual(CLEAN.clip_margin(window, 0.0, SIDE), window)
        self.assertEqual(CLEAN.clip_margin(window, CLEAN.CLIP_MARGIN_THOUSANDTHS, SIDE), [0, 22, 200, 98])
        moved = CLEAN.lift_rows(CLEAN.CLIP_MARGIN_THOUSANDTHS, SIDE)
        cut = CLEAN.clip_to_rect(self.opaque(), [0, 22, 200, 98], moved, moved)
        self.assertEqual(int(cut[22, 5]), 0)           # the moved top fades the two rows it lifted
        self.assertTrue(0 < int(cut[23, 5]) < 255)
        self.assertEqual(int(cut[24, 5]), 255)         # and the creature's head keeps its alpha
        self.assertEqual(int(cut[95, 5]), 255)         # the creature's own bottom row, whole
        self.assertTrue(0 < int(cut[96, 5]) < 255)    # and the fade is the two rows it lifted
        self.assertEqual(int(cut[97, 5]), 0)
        self.assertEqual(int(cut[98, 5]), 0)
        # A window is never emptied by it: twelve thousandths of a 200-px card is two rows, and a
        # margin that reaches the other end leaves one row of the creature rather than a blank card.
        self.assertEqual(CLEAN.clip_margin([0, 20, 200, 22], 1000.0, SIDE), [0, 21, 200, 22])
        self.assertEqual(CLEAN.clip_margin([0, 60, 200, 70], 1000.0, SIDE), [0, 69, 200, 70])
        # An end that is already an end of the card moves nothing, so it fades nothing either: no
        # printed line lies beyond it, and a ramp there takes the top of a head, or the feet, off.
        self.assertEqual(CLEAN.clip_margin([0, 0, 200, 200], 1000.0, SIDE), [0, 0, 200, 200])
        self.assertEqual(
            CLEAN.clip_margin([0, 0, 200, 100], CLEAN.CLIP_MARGIN_THOUSANDTHS, SIDE), [0, 0, 200, 98]
        )
        self.assertEqual(
            CLEAN.clip_margin([0, 20, 200, 200], CLEAN.CLIP_MARGIN_THOUSANDTHS, SIDE), [0, 22, 200, 200]
        )

    def test_a_margin_of_none_cuts_on_the_frame_and_leaves_the_figure_opaque(self):
        # The fades exist because a raised cut ends in the middle of a printed line. Ask for no raise
        # and the cut lands on the frame's own edges, where the last row is the creature: a ramp there
        # would take its feet off, and its ears, so a margin of none is a hard cut and nothing else.
        rows = CLEAN.lift_rows(0.0, SIDE)
        self.assertEqual(rows, 0)
        cut = CLEAN.clip_to_rect(self.opaque(), [0, 20, 200, 100], rows, rows)
        self.assertEqual(int(cut[20, 5]), 255)
        self.assertEqual(int(cut[19, 5]), 0)
        self.assertEqual(int(cut[99, 5]), 255)
        self.assertEqual(int(cut[100, 5]), 0)
        self.assertEqual(int(cut[105, 5]), 0)

    def test_the_clip_drops_only_the_strip_this_cut_tore_off_the_body(self):
        # A clip takes away, so a piece it leaves under 2% of the body is a sliver of the band it cut
        # through -- unless the served mask already held it apart, which is a part the earlier build
        # chose and this run has no licence to reconsider.
        source = served_with_torn_band()
        window = [0, 20, 200, 98]
        cut = CLEAN.clip_only_alpha(
            source, window, 0, CLEAN.lift_rows(CLEAN.CLIP_MARGIN_THOUSANDTHS, SIDE)
        )
        self.assertEqual(int(cut[96, 30]), 0)          # the torn strip: 36 px of a 4560-px body
        self.assertEqual(int(cut[62, 152]), 255)       # 36 px that were loose before the cut
        self.assertEqual(int(cut[62, 100]), 255)       # and the body, untouched above the fade
        heavy = np.array(source)
        heavy[94:105, 20:56] = 255                     # the same band, two rows above the lifted bottom
        kept = CLEAN.clip_only_alpha(heavy, window, 0, 2)
        self.assertEqual(int(kept[94, 30]), 255)       # 108 px is a part, not a sliver
        self.assertEqual(int(kept[62, 152]), 255)

    def test_copying_a_mask_is_the_bytes_that_went_in(self):
        # A clip-only run that cannot place a mask re-encodes nothing: lossless WebP round-trips
        # through a decoder, so a rewritten file is a changed file, and a changed file is a card a
        # reader has to compare that needed no comparing.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "in").mkdir()
            (root / "out").mkdir()
            MOD.write_alpha(served_with_torn_band(), root / "in" / "v1.webp")
            CLEAN.copy_whole(root / "in", root / "out", "v1.webp")
            self.assertEqual((root / "out" / "v1.webp").read_bytes(), (root / "in" / "v1.webp").read_bytes())
            self.assertFalse(list((root / "out").glob("*.tmp")))

    def test_the_writer_a_cut_reaches_is_the_writer_the_plain_run_used(self):
        # The path that does not cut hands its boolean mask to the same two calls the write it
        # has always made is built from, so a clipped set's neighbour cannot differ by encoding.
        mask = silhouette()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            MOD.write_mask(mask, root / "as-before.webp")
            MOD.write_alpha(MOD.mask_alpha(mask), root / "now.webp")
            self.assertEqual((root / "as-before.webp").read_bytes(), (root / "now.webp").read_bytes())
            with Image.open(root / "now.webp") as image:
                self.assertEqual(int((np.asarray(image.getchannel("A")) > 0).sum()), int(mask.sum()))


# --- the QA gate, which measures a built mask against its box and its picture ---

HEIGHT, WIDTH = 300, 200
# One Qwen box around a balloon-shaped body and the cloud it rides on: the pixels
# (40, 60) to (160, 260) of the 200x300 scan.
SCAN_BOX = [200, 200, 800, 867]
SCAN_ROW = {
    "version": "v-drifloon",
    "image_key": "scan-one.png",
    "figures": [{"label": "Drifloon", "box": SCAN_BOX}],
}
BROKEN_ROW = {
    "version": "v-broken",
    "image_key": "scan-two.png",
    "figures": [{"label": "X", "box": SCAN_BOX}],
}


def body_and_cloud():
    rows, cols = np.mgrid[0:HEIGHT, 0:WIDTH]
    body = ((rows - 184.5) / 75.0) ** 2 + ((cols - 99.5) / 60.0) ** 2 <= 1.0
    cloud = np.zeros((HEIGHT, WIDTH), dtype=bool)
    cloud[60:110, 55:145] = True
    return body, cloud


def painted_card(body, cloud):
    rgb = np.full((HEIGHT, WIDTH, 3), (90, 120, 170), dtype=np.uint8)
    rgb[body] = (120, 40, 160)
    rgb[cloud] = (240, 240, 245)
    return rgb


def row_with(box):
    return {"version": "v-box", "figures": [{"label": "x", "box": box}]}


class PartChecksTest(unittest.TestCase):
    def setUp(self):
        self.body, self.cloud = body_and_cloud()
        self.rgb = painted_card(self.body, self.cloud)

    def test_a_missing_part_is_suspect_on_the_box_and_the_colour(self):
        _, suspect = QA.part_metrics(self.body, SCAN_ROW, rgb=self.rgb)
        self.assertIn("box-undershoot", suspect)
        self.assertIn("colour-cluster", suspect)
        for check in (
            "tight-edge", "underfill", "box-rectangle", "ragged-edge", "many-components",
            "fragmented-area", "outside-frame", "lost-part",
        ):
            self.assertNotIn(check, suspect, f"{check} named a clean single-colour body")

    def test_the_same_mask_with_the_part_kept_passes(self):
        # N2: paired with the positive case, so an empty list here means the mask is
        # clean, not that the checks never fire.
        _, dropped = QA.part_metrics(self.body, SCAN_ROW, rgb=self.rgb)
        self.assertIn("colour-cluster", dropped)
        _, suspect = QA.part_metrics(self.body | self.cloud, SCAN_ROW, rgb=self.rgb)
        self.assertEqual(suspect, [])

    def test_ragged_multi_component_blob_is_suspect(self):
        mask = np.zeros((HEIGHT, WIDTH), dtype=bool)
        mask[60:80, 60:80] = True
        for top, left in [
            (40, 20), (40, 70), (40, 120), (50, 150), (90, 20),
            (90, 120), (100, 70), (100, 20), (110, 30), (110, 100),
        ]:
            mask[top:top + 4, left:left + 4] = True
        row = {"version": "v-blob", "figures": [{"label": "?", "box": [100, 133, 850, 400]}]}
        metrics, suspect = QA.part_metrics(mask, row)
        self.assertIn("ragged-edge", suspect)
        self.assertIn("many-components", suspect)
        self.assertIn("fragmented-area", suspect)
        self.assertGreater(metrics["components"], QA.MAX_COMPONENTS)
        self.assertGreater(metrics["fragment_area"], QA.MAX_FRAGMENT_AREA)

    def test_mask_running_off_the_picture_is_suspect(self):
        mask = np.zeros((HEIGHT, WIDTH), dtype=bool)
        mask[0:60, 40:100] = True
        metrics, suspect = QA.part_metrics(mask, SCAN_ROW)
        self.assertIn("outside-frame", suspect)
        self.assertLess(min(metrics["frame_margin"]), QA.FRAME_EDGE_MARGIN)

    def test_a_creature_cut_by_the_picture_is_not_blamed_for_the_picture(self):
        # S6: the box reaches the left and top edge, so the card cut the animal there.
        # Blaming the mask for a margin the grounding never had hides the real cases.
        row = row_with([0, 0, 800, 700])
        mask = np.zeros((HEIGHT, WIDTH), dtype=bool)
        mask[0:210, 0:160] = True
        _, suspect = QA.part_metrics(mask, row)
        self.assertNotIn("outside-frame", suspect)
        # The same silhouette in a box that sits away from the top has run off the painting.
        moved = row_with([0, 40, 800, 700])
        self.assertIn("outside-frame", QA.part_metrics(mask, moved)[1])

    def test_a_rebuild_that_loses_the_part_is_suspect(self):
        _, suspect = QA.part_metrics(
            self.body, SCAN_ROW, previous=self.body | self.cloud
        )
        self.assertIn("lost-part", suspect)

    def test_a_figure_less_row_is_not_measured(self):
        metrics, suspect = QA.part_metrics(
            np.zeros((HEIGHT, WIDTH), dtype=bool), {"version": "v-trainer", "figures": []}
        )
        self.assertEqual((metrics, suspect), ({}, []))
        # N2: the same call on a grounded row does measure, so the emptiness above is the
        # trainer card and not a check that quietly stopped working.
        measured, named = QA.part_metrics(self.body, SCAN_ROW, rgb=self.rgb)
        self.assertTrue(measured)
        self.assertIn("box-undershoot", named)

    def test_box_pixels_come_from_the_grounding_union(self):
        row = {
            "version": "v", "figures": [
                {"label": "a", "box": [200, 200, 400, 400]},
                {"label": "b", "box": [300, 500, 800, 900]},
            ]
        }
        self.assertEqual(QA.box_pixels(row, WIDTH, HEIGHT), [40, 60, 160, 270])

    def test_box_pixels_are_ordered_and_clamped(self):
        # S8: an out-of-picture box slices to nothing, and a mean over nothing is a NaN.
        self.assertEqual(QA.box_pixels(row_with([900, 500, 100, 200]), WIDTH, HEIGHT), [20, 60, 180, 150])
        self.assertEqual(QA.box_pixels(row_with([1050, 20, 1100, 60]), WIDTH, HEIGHT), [200, 6, 201, 18])

    def test_an_edge_with_nothing_to_read_measures_zero(self):
        # S8: a box past the bottom of the picture leaves a band with no rows, and the
        # mean of that is a NaN, which `json.dumps` writes as bare NaN -- invalid JSON.
        mask = np.zeros((HEIGHT, WIDTH), dtype=bool)
        mask[60:110, 55:145] = True
        metrics, _ = QA.part_metrics(mask, row_with([0, 1000, 800, 1000]))
        self.assertEqual(metrics["edge_reach"], {"left": 0.0, "bottom": 0.0})
        self.assertNotIn("NaN", json.dumps(metrics))

    def test_a_colour_short_by_one_pixel_is_not_a_lost_part(self):
        # S7: (share of the box, share the mask covers, share beyond each mask edge).
        # One pixel of overshoot on a 300-row scan is 0.33% of the card, which is the
        # quantization the check must not read as a missing part; four pixels is a side.
        cluster = (0.30, 0.0, [0.0, 0.0, 0.0, 0.60])
        self.assertEqual(QA.missed_clusters([cluster], [0.0, 0.0, 0.0, 1 / HEIGHT]), [])
        self.assertEqual(QA.missed_clusters([cluster], [0.0, 0.0, 0.0, 4 / HEIGHT]), [cluster])

    def test_print_the_silhouette_carries_outside_the_picture_is_measured(self):
        window = [0, 0, WIDTH, 120]        # the painting, down to row 120 of the fixture scan
        row = row_with([0, 0, 1000, 1000])
        mask = np.zeros((HEIGHT, WIDTH), dtype=bool)
        mask[40:100, 40:120] = True        # 4800 px of creature, inside the picture
        mask[150:170, 40:100] = True       # 1200 px of the attack line under it
        metrics, suspect = QA.part_metrics(mask, row, rect=window, full_art=True)
        self.assertEqual(metrics["text_under_mask"], 0.2)     # 1200 of the mask's 6000 px
        self.assertIn("text-under-mask", suspect)
        # A full-art silhouette the cut already took the line off has nothing to report.
        clean = np.zeros((HEIGHT, WIDTH), dtype=bool)
        clean[40:100, 40:120] = True
        quiet, named = QA.part_metrics(clean, row, rect=window, full_art=True)
        self.assertEqual(quiet["text_under_mask"], 0.0)
        self.assertNotIn("text-under-mask", named)
        # On a window card the print never sat on the painting, so where its silhouette ends is
        # not a measurement of text: the number is not written and nothing is named.
        halves, named = QA.part_metrics(mask, row, rect=window)
        self.assertNotIn("text_under_mask", halves)
        self.assertNotIn("text-under-mask", named)

    def test_a_silhouette_over_most_of_the_scan_is_measured(self):
        # A hover that lifts the frame's background with the figure is the failure no other
        # check sees: the mask is whole, and whole because it grabbed the card.
        mask = np.zeros((HEIGHT, WIDTH), dtype=bool)
        mask[0:180, :] = True              # 36000 of the scan's 60000 px
        metrics, suspect = QA.part_metrics(mask, row_with([0, 0, 1000, 600]))
        self.assertEqual(metrics["covers_card"], 0.6)
        self.assertIn("covers-card", suspect)
        small = np.zeros((HEIGHT, WIDTH), dtype=bool)
        small[0:60, :] = True              # a quarter of the card, which is what a hover does
        quiet, named = QA.part_metrics(small, row_with([0, 0, 1000, 200]))
        self.assertEqual(quiet["covers_card"], 0.2)
        self.assertNotIn("covers-card", named)

    def test_a_slab_square_to_the_picture_edge_is_flagged(self):
        mask = np.zeros((HEIGHT, WIDTH), dtype=bool)
        mask[100:200, 40:120] = True       # the creature
        mask[60:260, 190:200] = True       # background, straight along the window's side
        metrics, suspect = QA.part_metrics(
            mask, row_with([0, 0, 1000, 1000]), rect=[0, 0, WIDTH, HEIGHT]
        )
        self.assertEqual(metrics["straight_side"][0], "right")
        self.assertGreater(metrics["straight_side"][1], QA.MAX_STRAIGHT_RUN)
        self.assertIn("straight-side", suspect)

    def test_a_round_figure_that_grazes_the_window_is_not_flagged(self):
        rows, cols = np.mgrid[0:HEIGHT, 0:WIDTH]
        mask = ((rows - 150) / 90.0) ** 2 + ((cols - 109) / 90.0) ** 2 <= 1.0   # touches col 199
        metrics, suspect = QA.part_metrics(
            mask, row_with([0, 0, 1000, 1000]), rect=[0, 0, WIDTH, HEIGHT]
        )
        self.assertEqual(metrics["straight_side"][0], "right")
        self.assertLess(metrics["straight_side"][1], QA.MAX_STRAIGHT_RUN)
        self.assertNotIn("straight-side", suspect)

    def test_a_body_that_runs_past_the_window_is_not_read_as_a_straight_side(self):
        # A creature wider than the painting cut it: along the window's bottom it has no side of
        # its own, and the print it carries is text-under-mask's business, not this one's.
        mask = np.zeros((HEIGHT, WIDTH), dtype=bool)
        mask[100:250, 40:160] = True
        metrics, suspect = QA.part_metrics(
            mask, row_with([0, 0, 1000, 1000]), rect=[0, 0, WIDTH, 200]
        )
        self.assertEqual(metrics.get("straight_side", ["", 0.0])[1], 0.0)
        self.assertNotIn("straight-side", suspect)


class ClusterStrideTest(unittest.TestCase):
    def test_a_box_under_512_px_is_read_whole(self):
        # N4: this is the one check that looks for a part by its colour, and a flame tip
        # is thinner than any stride, so a scan-sized crop is not sampled.
        self.assertEqual(QA.cluster_stride((300, 200)), 1)
        self.assertEqual(QA.cluster_stride((280, 512)), 1)

    def test_a_bigger_crop_is_sampled_to_the_stride_budget(self):
        self.assertEqual(QA.cluster_stride((1400, 2000)), 8)


class LabConversionTest(unittest.TestCase):
    """The one sRGB-to-Lab conversion, against the values CIE publishes for three primaries.

    Every colour measure reads this pair. A matrix multiplied the wrong way round still ranks two
    pictures the same distance apart, so nothing that compares cards catches it; white coming out
    above L 100 does.
    """

    def lab(self, *triplet):
        return QA.to_lab(np.array([[triplet]], dtype=np.uint8))[0, 0]

    def test_white_is_maximal_lightness_and_no_colour(self):
        lightness, a, b = self.lab(255, 255, 255)
        self.assertAlmostEqual(lightness, 100.0, delta=0.02)
        self.assertAlmostEqual(a, 0.0, delta=0.02)
        self.assertAlmostEqual(b, 0.0, delta=0.02)

    def test_mid_grey_sits_at_the_linear_fallback_lightness(self):
        lightness, a, b = self.lab(128, 128, 128)
        self.assertAlmostEqual(lightness, 53.59, delta=0.05)
        self.assertAlmostEqual(a, 0.0, delta=0.05)
        self.assertAlmostEqual(b, 0.0, delta=0.05)

    def test_pure_red_is_the_reference_chromatic_red(self):
        lightness, a, b = self.lab(255, 0, 0)
        self.assertAlmostEqual(lightness, 53.24, delta=0.1)
        self.assertAlmostEqual(a, 80.09, delta=0.2)
        self.assertAlmostEqual(b, 67.20, delta=0.2)


class CutoutColourMeasuresTest(unittest.TestCase):
    """Laying one version's cut-out over a scan, on pictures made to tell two things apart.

    A bright scan of the right figure and a recoloured printing of another both move the raw
    colour distance; only one of them is the wrong picture. Each case is paired with the number
    that separates it, so a measure that stopped discriminating fails here rather than on a card.
    """

    HEIGHT, WIDTH = 120, 80
    COOL = (50, 75, 100)  # hue 210, saturation 0.5
    WARM = (240, 180, 120)  # hue 30, the same saturation

    def cutout(self, colour, alpha=255):
        rows, cols = np.mgrid[0:self.HEIGHT, 0:self.WIDTH]
        figure = ((rows - 62.0) / 42.0) ** 2 + ((cols - 40.0) / 26.0) ** 2 <= 1.0
        rgba = np.zeros((self.HEIGHT, self.WIDTH, 4), dtype=np.uint8)
        rgba[figure] = (*colour, alpha)
        return rgba

    def field(self, colour):
        return np.tile(np.array(colour, dtype=np.uint8), (self.HEIGHT, self.WIDTH, 1))

    def test_a_brighter_scan_of_the_same_picture_stays_the_same_picture(self):
        # Every channel doubled: the pigments are unchanged, only the light on them is, which is
        # what a scan under a lamp is. Raw distance calls that a mismatch; hue does not, and the
        # chroma moves a little instead of across the card.
        measures = QA.cutout_measures(self.cutout(self.COOL), self.field(tuple(c * 2 for c in self.COOL)))
        self.assertGreater(measures["colour_diff"], 0.25)
        self.assertEqual(measures["hue_shift"], 0.0)
        self.assertLess(measures["chroma_diff"], 0.15)
        self.assertAlmostEqual(measures["scan_sat"], measures["cut_sat"], delta=0.001)
        self.assertEqual(measures["scan_hue_spread"], 0.0)

    def test_the_same_shape_printed_in_another_hue_answers_for_another_figure(self):
        # The same saturation, a half-turn over in hue: the picture is of a different creature,
        # and only the colour pair is allowed to say so.
        measures = QA.cutout_measures(self.cutout(self.COOL), self.field(self.WARM))
        self.assertEqual(measures["hue_shift"], 180.0)
        self.assertGreater(measures["chroma_diff"], 0.35)
        self.assertAlmostEqual(measures["scan_sat"], measures["cut_sat"], delta=0.001)

    def test_a_pastel_rainbow_spreads_hues_a_flat_printing_does_not(self):
        rainbow = np.zeros((self.HEIGHT, self.WIDTH, 3), dtype=np.uint8)
        bands = [(245, 190, 200), (245, 235, 180), (190, 235, 200), (180, 225, 245), (215, 190, 245)]
        for index, colour in enumerate(bands):
            rainbow[index * 24:(index + 1) * 24] = colour
        cutout = self.cutout(self.COOL)
        spread = QA.cutout_measures(cutout, rainbow)
        self.assertGreater(spread["scan_hue_spread"], 45.0)
        self.assertLess(spread["scan_sat"], 0.35)
        # One hue across the card, however bright, has nothing to spread.
        self.assertEqual(QA.cutout_measures(cutout, self.field(self.COOL))["scan_hue_spread"], 0.0)

    def test_the_upper_window_answers_for_the_creature_and_not_the_frame(self):
        # The creature's own colour above, a rainbow frame below it: the whole figure reads as a
        # printing of another painting, and the part the figure is drawn in still matches.
        cutout = self.cutout((120, 180, 240))
        scan = self.field((120, 180, 240))
        for index, colour in enumerate([(245, 190, 200), (245, 235, 180), (190, 235, 200), (180, 225, 245)]):
            scan[54 + index * 13:67 + index * 13] = colour
        measures = QA.cutout_measures(cutout, scan)
        self.assertGreater(measures["hue_shift"], 20.0)
        self.assertGreater(measures["scan_hue_spread"], 60.0)
        self.assertEqual(measures["hue_shift_top"], 0.0)
        self.assertEqual(measures["scan_hue_spread_top"], 0.0)

    def test_a_grey_figure_has_no_hue_to_argue_about(self):
        # Not enough colour is answered as nothing to say, not as a reassuring zero.
        measures = QA.cutout_measures(self.cutout((120, 120, 120)), self.field((180, 180, 180)))
        self.assertIsNone(measures["hue_shift"])
        self.assertIsNone(measures["scan_hue_spread"])
        self.assertEqual(measures["scan_sat"], 0.0)
        self.assertAlmostEqual(measures["colour_diff"], 60.0 / 255.0, delta=0.001)
        self.assertLess(measures["chroma_diff"], 0.02)

    def test_a_cut_out_on_the_scan_it_came_from_agrees_at_its_own_edge(self):
        cutout = self.cutout(self.COOL)
        scan = self.field((210, 210, 215))
        rows, cols = np.mgrid[0:self.HEIGHT, 0:self.WIDTH]
        scan[((rows - 62.0) / 42.0) ** 2 + ((cols - 40.0) / 26.0) ** 2 <= 1.0] = self.COOL
        measures = QA.cutout_measures(cutout, scan)
        self.assertEqual(measures["colour_diff"], 0.0)
        self.assertEqual(measures["chroma_diff"], 0.0)
        self.assertEqual(measures["hue_shift"], 0.0)
        self.assertGreater(measures["edge_support"], 0.9)

    def test_every_measurement_reports_its_upper_window(self):
        measures = QA.cutout_measures(self.cutout(self.COOL), self.field(self.WARM))
        for name in QA.MEMBER_MEASURES:
            self.assertIn(name, measures, f"{name} is summed over and never written")
        for name in ("colour_diff", "chroma_diff", "hue_shift", "scan_sat", "cut_sat", "scan_hue_spread"):
            self.assertIn(f"{name}_top", measures)


class MemberSummaryTest(unittest.TestCase):
    # One card claims the cut-out was drawn on it, two have no grounding row at all, and the
    # rest are other printings of the version -- the three states a member line can be in.
    OWNERS = (True, False, False, None, False, False, None, False, False, False)

    def rows(self, colour_diffs=None):
        diffs = colour_diffs or [0.2] * len(self.OWNERS)
        return [
            {
                "version": "v-a",
                "ct_id": str(index),
                "name": f"card {index}",
                "owner": owner,
                "colour_diff": diffs[index],
            }
            for index, owner in enumerate(self.OWNERS)
        ]

    def summary(self, rows):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            QA.print_member_summary(rows, {"no-cutout": 0, "no-scan": 1, "bad-name": 0})
        return out.getvalue().splitlines()

    def cells(self, lines, name):
        line = next(line for line in lines if line.startswith(f"{name} "))
        return [float(cell) for cell in line.split()[1:]]

    def test_the_table_reports_percentiles_over_every_card(self):
        rows = self.rows([index / 100.0 for index in range(1, 11)])
        lines = self.summary(rows)
        header = next(line for line in lines if line.startswith("measurement"))
        for percent in QA.MEMBER_PERCENTILES:
            self.assertIn(f"p{percent}", header)
        self.assertNotIn("owner", header)
        cells = self.cells(lines, "colour_diff")
        self.assertEqual(len(cells), len(QA.MEMBER_PERCENTILES))
        self.assertEqual(cells, sorted(cells))
        self.assertAlmostEqual(cells[1], 0.055, places=4)
        self.assertAlmostEqual(cells[3], 0.0973, places=4)
        # A measurement no row carries is not a zero: the table says it does not know.
        self.assertIn("-", next(line for line in lines if line.startswith("hue_shift ")))

    def test_the_printing_claimed_as_drawn_on_is_not_split_out_of_the_table(self):
        # The claimed card is the outlier here. A table split by the claim would hide it in its
        # own column; this one carries it into the tail of every percentile.
        cells = self.cells(self.summary(self.rows([0.9] + [0.1] * 9)), "colour_diff")
        self.assertEqual(cells[:2], [0.1, 0.1])
        self.assertGreater(cells[3], 0.5)

    def test_the_counts_say_which_rows_the_grounding_file_grounds(self):
        line = self.summary(self.rows())[0]
        self.assertIn("measured 10", line)
        self.assertIn("claimed as drawn on 1", line)
        self.assertIn("another printing of the version 7", line)
        self.assertIn("no grounding row 2", line)

    def test_the_report_row_keeps_the_claim_as_a_column(self):
        # Nothing downstream reads it as an exemption; it is there to be looked at.
        member = {"version": "v-a", "ct_id": "12", "name": "x", "owner": True, "scan": Path("12_x.jpg")}
        self.assertEqual(
            QA.member_line(member), {"version": "v-a", "ct_id": "12", "name": "x", "owner": True}
        )


class SummaryTest(unittest.TestCase):
    def test_a_check_that_was_not_asked_for_says_so(self):
        # N3: a count of zero reads like a clean catalog; an option that was not given
        # is not a measurement.
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            QA.print_summary(10, {"underfill": 2}, 8, unmeasured=("colour-cluster",))
        lines = {line.split()[0]: line for line in out.getvalue().splitlines() if line.startswith("  ")}
        self.assertIn("not measured for 10 rows", lines["colour-cluster"])
        self.assertNotIn("%", lines["colour-cluster"])
        self.assertIn("2", lines["underfill"])
        self.assertIn("%", lines["lost-part"])


class GateRunTest(unittest.TestCase):
    def build(self, root, alpha, rows=(SCAN_ROW,)):
        (root / "masks").mkdir()
        (root / "objects").mkdir()
        MOD.write_mask(alpha, root / "masks" / "v-drifloon.webp")
        body, cloud = body_and_cloud()
        Image.fromarray(painted_card(body, cloud), "RGB").save(
            root / "objects" / SCAN_ROW["image_key"]
        )
        (root / "rows.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))

    def gate(self, root, *extra):
        argv = [
            "--jsonl", str(root / "rows.jsonl"),
            "--masks", str(root / "masks"),
            "--report", str(root / "report.jsonl"),
            "--cards", str(root / "objects"),
            "--placeholders", str(root / "no-placeholders.txt"),
        ]
        return QA.main([*argv, *extra])

    def report_row(self, root, version="v-drifloon"):
        rows = [json.loads(line) for line in (root / "report.jsonl").read_text().splitlines()]
        return next(row for row in rows if row["version"] == version)

    def test_report_only_measures_and_changes_no_pass_list(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.build(root, body_and_cloud()[0])
            (root / "pass.txt").write_text("v-untouched.webp\n")
            self.assertEqual(self.gate(root, "--report-only", "--pass-list", str(root / "pass.txt")), 0)
            self.assertEqual((root / "pass.txt").read_text(), "v-untouched.webp\n")
            row = self.report_row(root)
            self.assertTrue(row["pass"])
            self.assertIn("box-undershoot", row["suspect"])
            self.assertIn("colour-cluster", row["suspect"])

    def test_enforce_prunes_a_suspect_version(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.build(root, body_and_cloud()[0])
            self.gate(root, "--enforce", "--pass-list", str(root / "pass.txt"))
            self.assertEqual((root / "pass.txt").read_text(), "")
            self.assertIn("box-undershoot", self.report_row(root)["reasons"])

    def test_without_enforce_today_pass_list_is_unchanged(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.build(root, body_and_cloud()[0])
            self.gate(root, "--pass-list", str(root / "pass.txt"))
            self.assertEqual((root / "pass.txt").read_text(), "v-drifloon.webp\n")
            # B3: the new checks are reported, and without --enforce they decide nothing.
            row = self.report_row(root)
            self.assertIn("colour-cluster", row["suspect"])
            self.assertTrue(row["pass"])

    def test_a_mask_that_will_not_decode_fails_its_row_and_not_the_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            body, cloud = body_and_cloud()
            self.build(root, body, rows=(BROKEN_ROW, SCAN_ROW))
            (root / "masks" / "v-broken.webp").write_bytes(NOT_A_WEBP)
            self.assertEqual(self.gate(root, "--pass-list", str(root / "pass.txt")), 0)
            broken = self.report_row(root, "v-broken")
            self.assertFalse(broken["pass"])
            self.assertTrue(broken["reasons"][0].startswith("decode:"))
            # The readable mask behind it is still measured and still listed.
            self.assertIn("box_gap", self.report_row(root))
            self.assertEqual((root / "pass.txt").read_text(), "v-drifloon.webp\n")

    def test_a_scan_that_will_not_decode_is_recorded_on_the_row(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.build(root, body_and_cloud()[0])
            (root / "objects" / SCAN_ROW["image_key"]).write_bytes(NOT_A_WEBP)
            self.assertEqual(self.gate(root, "--pass-list", str(root / "pass.txt")), 0)
            row = self.report_row(root)
            self.assertEqual(row["parts_error"], "UnidentifiedImageError")
            self.assertTrue(row["pass"])
            self.assertEqual((root / "pass.txt").read_text(), "v-drifloon.webp\n")

    def rects_file(self, root, **over):
        record = {"ct_id": "1", "version": "v-drifloon", "layout": "bleed", "usable": True,
                  "rect": {"x": 100, "y": 100, "w": 800, "h": 400}}
        record.update(over)
        path = root / "rects.jsonl"
        path.write_text(json.dumps(record) + "\n")
        return path

    def test_rects_put_the_picture_on_the_report_and_decide_nothing(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.build(root, body_and_cloud()[0])
            (root / "pass.txt").write_text("v-drifloon.webp\n")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(self.gate(root, "--report-only", "--rects", str(self.rects_file(root))), 0)
            row = self.report_row(root)
            self.assertGreater(row["text_under_mask"], QA.MAX_TEXT_UNDER_MASK)
            self.assertIn("text-under-mask", row["suspect"])
            self.assertAlmostEqual(row["covers_card"], 0.236, places=2)
            self.assertNotIn("covers-card", row["suspect"])
            # The body runs past the window, so it has no side there to call straight.
            self.assertNotIn("straight_side", row)
            self.assertTrue(row["pass"])
            self.assertEqual((root / "pass.txt").read_text(), "v-drifloon.webp\n")
            self.assertIn("by_agreement=1", out.getvalue())

    def test_the_gate_reads_a_window_by_the_scan_of_its_own_row(self):
        # Both jobs pick the rectangle the same way, or a report describes a cut nobody made: the
        # record measured on the scan the row was grounded on answers even where the version's other
        # printings spread past the slack, and it is that record's own layout that says whether the
        # silhouette carries print. The sibling below is the full-art one, and it is not asked.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.build(root, body_and_cloud()[0])
            path = self.rects_file(root, layout="halfart", scan_file="objects/scan-one.PNG")
            apart = {"ct_id": "2", "version": "v-drifloon", "layout": "bleed", "usable": True,
                     "rect": {"x": 0, "y": 400, "w": 1000, "h": 400}, "scan_file": "other.png"}
            path.write_text(path.read_text() + json.dumps(apart) + "\n")
            (root / "pass.txt").write_text("v-drifloon.webp\n")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(self.gate(root, "--report-only", "--rects", str(path)), 0)
            self.assertIn("windowed=1 by_scan=1 by_agreement=0 not_clipped=0", out.getvalue())
            row = self.report_row(root)
            self.assertNotIn("text_under_mask", row)   # the record the scan named is a window card
            self.assertGreater(row["covers_card"], 0)  # and the version was measured all the same
            self.assertTrue(row["pass"])
            self.assertEqual((root / "pass.txt").read_text(), "v-drifloon.webp\n")

    def test_enforce_fails_the_silhouette_that_holds_the_print(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.build(root, body_and_cloud()[0])
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(self.gate(
                    root, "--enforce", "--pass-list", str(root / "pass.txt"),
                    "--rects", str(self.rects_file(root)),
                ), 0)
            self.assertEqual((root / "pass.txt").read_text(), "")
            self.assertIn("text-under-mask", self.report_row(root)["reasons"])

    def test_a_window_card_reports_no_print_under_its_silhouette(self):
        # The rectangle is still where the painting ends, so the half-art row keeps its side
        # check and loses the one that only means something where text sits over the art.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.build(root, body_and_cloud()[0])
            path = self.rects_file(root, layout="halfart")
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(self.gate(root, "--report-only", "--rects", str(path)), 0)
            self.assertNotIn("text_under_mask", self.report_row(root))

    def test_a_run_without_rects_says_the_picture_checks_were_not_measured(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.build(root, body_and_cloud()[0])
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(self.gate(root, "--report-only"), 0)
            lines = {line.split()[0]: line for line in out.getvalue().splitlines() if line.startswith("  ")}
            self.assertIn("not measured for 1 rows", lines["text-under-mask"])
            self.assertIn("not measured for 1 rows", lines["straight-side"])
            self.assertIn("%", lines["covers-card"])     # this one asked for no new option
            self.assertNotIn("text_under_mask", self.report_row(root))

    def test_a_rect_card_list_without_rectangles_is_refused(self):
        # --cards of the cleaner's kind is a version list; the gate already spends --cards on the
        # scans it reads its colours from, so the two options cannot be one.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.build(root, body_and_cloud()[0])
            (root / "cards.csv").write_text("ct_id,version,layout\n")
            err = io.StringIO()
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(err):
                self.gate(root, "--report-only", "--rect-cards", str(root / "cards.csv"))
            self.assertIn("--rect-cards is the version list of --rects", err.getvalue())
            err = io.StringIO()
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(err):
                self.gate(root, "--report-only", "--rects", str(root / "nowhere.jsonl"))
            self.assertIn("--rects is not a file", err.getvalue())

    def test_a_pass_list_is_still_required_when_the_gate_decides(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                self.gate(root)

    def test_enforce_is_not_silently_a_no_op_with_report_only(self):
        # N8
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.build(root, body_and_cloud()[0])
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                self.gate(root, "--report-only", "--enforce", "--pass-list", str(root / "pass.txt"))

    def test_the_gate_refuses_to_write_over_its_own_rows(self):
        # S9: rows are read in full before the first output opens, so an output aimed at
        # the grounding file turns the catalog into the report and reports success.
        for flag in ("--report", "--pass-list"):
            with self.subTest(flag=flag), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                self.build(root, body_and_cloud()[0])
                argv = [
                    "--jsonl", str(root / "rows.jsonl"),
                    "--masks", str(root / "masks"),
                    "--report", str(root / "rows.jsonl" if flag == "--report" else root / "report.jsonl"),
                    "--report-only",
                    "--placeholders", str(root / "no-placeholders.txt"),
                ]
                if flag == "--pass-list":
                    argv += ["--pass-list", str(root / "rows.jsonl")]
                with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                    QA.main(argv)
                self.assertIn('"version": "v-drifloon"', (root / "rows.jsonl").read_text())


# --- reviewed override rows: data a person wrote, which replaces the grounding row of its version ---

LARGE = "facebook/sam2.1-hiera-large"


def jsonl_text(rows):
    return "".join(json.dumps(row) + "\n" for row in rows)


def override_row(**fields):
    """One readable reviewed row, with the fields a test is not about filled in."""
    row = {
        "version": "v-one",
        "scan_file": "111_one.jpg",
        "note": "the shell came back hollow on every printing",
        "figures": [{"label": "body", "box": [250, 250, 750, 750]}],
    }
    row.update(fields)
    return row


def scan_file(path, width, height):
    """A real scan of a known size, since a sharper printing is chosen from what is on disk."""
    path.parent.mkdir(parents=True, exist_ok=True)
    Image.new("RGB", (width, height), (30, 60, 90)).save(path, format="JPEG")


def alpha_of(path):
    with Image.open(path) as image:
        return np.asarray(image.getchannel("A"))


class OverrideRowTest(unittest.TestCase):
    """The file a person edits, read the way the builder reads it: every refusal names its line."""

    def read(self, rows):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "overrides.jsonl"
            path.write_text(jsonl_text(rows), encoding="utf-8")
            return MOD.load_overrides(path)

    def refuse(self, bad, line=3):
        filler = [override_row(version="v-filler-a"), override_row(version="v-filler-b")]
        with self.assertRaises(SystemExit) as caught:
            self.read(filler[: line - 1] + [bad])
        return str(caught.exception)

    def test_a_read_row_carries_the_defaults_the_builder_asks_for(self):
        overrides = self.read([override_row()])
        self.assertEqual(list(overrides), ["v-one"])
        row = overrides["v-one"]
        self.assertEqual(row["scan_file"], "111_one.jpg")
        self.assertEqual(row["note"], "the shell came back hollow on every printing")
        self.assertEqual(row["figures"], [{"label": "body", "box": [250.0, 250.0, 750.0, 750.0]}])
        self.assertIsNone(row["sam_model"])
        self.assertIsNone(row["select"])
        self.assertIsNone(row["clean"])
        self.assertEqual(row["shapes"], [])
        self.assertEqual(row["exclude"], [])

    def test_no_file_of_rows_is_no_reviews_at_all(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.assertEqual(MOD.load_overrides(None), {})
            self.assertEqual(MOD.load_overrides(root / "absent.jsonl"), {})
            blank = root / "blank.jsonl"
            blank.write_text("\n   \n", encoding="utf-8")
            self.assertEqual(MOD.load_overrides(blank), {})

    def test_the_rows_shipped_with_the_builder_are_readable(self):
        """What the builder reads by default is what a refused row would stop a run on."""
        overrides = MOD.load_overrides(MOD.OVERRIDES)
        self.assertTrue(overrides)
        for version, row in overrides.items():
            with self.subTest(version=version):
                self.assertTrue(row["scan_file"])
                self.assertNotIn("/", row["scan_file"])   # a bare file under --objects, not a path
                self.assertTrue(row["figures"] or row["shapes"])

    def test_an_unreadable_row_names_its_line_and_the_reason(self):
        ellipse = {"ellipse": [500, 500, 200, 100]}
        cases = [
            (override_row(image_key="one.jpg"), "scan_file, not image_key"),
            (override_row(colour="gold"), "unknown key"),
            (override_row(version=""), "missing version"),
            (override_row(scan_file=""), "missing scan_file"),
            (override_row(note=""), "missing note"),
            (override_row(sam_model="huge"), "sam_model"),
            (override_row(select="widest"), "select"),
            (override_row(coordinate_space="scan_pixels"), "coordinate_space"),
            (override_row(clean="maybe"), "clean"),
            (override_row(figures=[{"label": "body", "box": [0, 0, 1200, 10]}]), "outside 0..1000"),
            (override_row(figures=[{"label": "body", "box": [0, 0, 10]}]), "must be 4 numbers"),
            (override_row(figures=[{"label": "body", "box": ["wide", 0, 10, 10]}]), "must be a number"),
            (override_row(figures=[], shapes=[{"ellipse": [500, 500, True, 100]}]), "must be a number"),
            (override_row(exclude=[[0, 0, 1200, 10]]), "outside 0..1000"),
            (override_row(figures=[{"box": [0, 0, 10, 10], "side": "left"}]), "a label and a box"),
            (override_row(figures=[], shapes=[{"ellipse": [500, 500, 1200, 100]}]), "outside 0..1000"),
            (override_row(figures=[], shapes=[{"ellipse": [-20, 500, 200, 100]}]), "outside 0..1000"),
            (override_row(figures=[], shapes=[{"ellipse": [500, -1, 200, 100]}]), "outside 0..1000"),
            (override_row(figures=[], shapes=[{"ellipse": [500, 500, 0, 100]}]), "rx and ry"),
            (override_row(figures=[], shapes=[{"ellipse": [500, 500, 200, -3]}]), "rx and ry"),
            (override_row(figures=[], shapes=[{"ellipse": [500, 500, 1200, -3]}]), "rx and ry"),
            (override_row(figures=[], shapes=[{"fade_top": [100, 200]}]), "an ellipse"),
            (override_row(figures=[], shapes=[{"ellipse": [500, 500, 200, 100], "feather": 4}]), "a shape is"),
            (
                override_row(figures=[], shapes=[dict(ellipse, fade_top=[400, 400])]),
                "a fade needs",
            ),
            (
                override_row(figures=[], shapes=[dict(ellipse, fade_top=[600, 300])]),
                "a fade needs",
            ),
            (override_row(figures=[]), "neither figures nor shapes"),
            (override_row(figures=[], exclude=[[10, 10, 20, 20]]), "neither figures nor shapes"),
            (override_row(exclude=[[10, 10, 20, 900, 30]]), "must be 4 numbers"),
            (override_row(exclude=[[10, 10, 20]]), "must be 4 numbers"),
        ]
        for bad, reason in cases:
            with self.subTest(reason=reason):
                message = self.refuse(bad)
                self.assertIn("line 3", message)
                self.assertIn(reason, message)

    def test_a_version_written_twice_is_refused_on_the_line_that_repeats(self):
        message = self.refuse(override_row(version="v-filler-b"))
        self.assertIn("line 3", message)
        self.assertIn("twice", message)

    def test_a_line_that_is_not_json_is_refused_with_the_number_it_sits_on(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "overrides.jsonl"
            path.write_text(jsonl_text([override_row()]) + "{version: v-one}\n", encoding="utf-8")
            with self.assertRaises(SystemExit) as caught:
                MOD.load_overrides(path)
            self.assertIn("line 2", str(caught.exception))

    def test_every_reviewed_version_is_built_even_without_a_grounding_row(self):
        rows = [card_row("v-one", [CARD_BOX]), card_row("v-two", [CARD_BOX])]
        overrides = {
            "v-one": MOD.parse_override(override_row(version="v-one"), 1),
            "v-three": MOD.parse_override(override_row(version="v-three"), 1),
        }
        jobs = MOD.build_jobs(rows, overrides)
        self.assertEqual([job["version"] for job in jobs], ["v-one", "v-two", "v-three"])
        self.assertIs(jobs[0]["override"], overrides["v-one"])
        self.assertIsNone(jobs[0]["row"])              # the grounding row it replaces is not used
        self.assertIsNone(jobs[1]["override"])
        self.assertIs(jobs[1]["row"], rows[1])         # a version nobody reviewed is as it was
        self.assertIs(jobs[2]["override"], overrides["v-three"])   # reviewed, and no row grounds it
        self.assertIsNone(jobs[2]["row"])
        only = MOD.build_jobs(rows, overrides, only_overrides=True)
        self.assertEqual([job["version"] for job in only], ["v-one", "v-three"])
        self.assertEqual([job["override"] for job in only], list(overrides.values()))
        self.assertTrue(all(job["row"] is None for job in only))


class ReviewedShapeTest(unittest.TestCase):
    def test_an_ellipse_scales_each_axis_by_the_size_of_that_axis(self):
        width, height = 868, 1212
        alpha = MOD.shape_alpha({"ellipse": [500, 500, 200, 400]}, width, height)
        self.assertEqual(alpha.shape, (height, width))
        self.assertEqual(int(alpha[606, 434]), 255)  # the centre of the card, and of the shape
        for row, column in [(606, 261), (606, 607), (122, 434), (1090, 434)]:
            self.assertEqual(int(alpha[row, column]), 255, f"just inside at {row}, {column}")
        for row, column in [(606, 260), (606, 608), (121, 434), (1091, 434)]:
            self.assertEqual(int(alpha[row, column]), 0, f"just outside at {row}, {column}")

    def test_a_shape_given_as_equal_thousandths_is_not_a_circle_on_the_scan(self):
        width, height = 868, 1212
        alpha = MOD.shape_alpha({"ellipse": [500, 500, 100, 100]}, width, height)
        # 100 thousandths is 86.8 px across and 121.2 px down, so the two ends fall apart.
        self.assertEqual(int(alpha[606, 520]), 255)
        self.assertEqual(int(alpha[606, 521]), 0)
        self.assertEqual(int(alpha[727, 434]), 255)
        self.assertEqual(int(alpha[728, 434]), 0)

    def test_a_shape_fades_in_rather_than_starting_on_a_hard_row(self):
        width, height = 200, 400
        alpha = MOD.shape_alpha(
            {"ellipse": [500, 500, 500, 500], "fade_top": [100, 300]}, width, height
        )
        column = alpha[:, 100]      # the shape holds this whole column, so only the fade is left
        self.assertEqual(int(column[0]), 0)
        self.assertEqual(int(column[39]), 0)
        self.assertEqual(int(column[40]), 0)        # y0
        self.assertEqual(int(column[120]), 255)     # y1
        self.assertEqual(int(column[121]), 255)
        self.assertEqual(int(column[399]), 255)     # and every row below the fade
        rising = column[40:121].astype(int)
        self.assertTrue(bool(np.all(np.diff(rising) > 0)))

    def test_a_shape_is_joined_after_the_cleanup_that_would_have_dropped_it(self):
        width, height = 200, 300
        body = np.zeros((height, width), dtype=bool)
        body[40:100, 40:100] = True                 # 3600 px, so the speck floor is 32 px
        shape = {"ellipse": [700, 800, 10, 10], "fade_top": None}   # about 19 px of shell
        override = MOD.parse_override(override_row(shapes=[shape]), 1)
        joined_first = body | (MOD.shape_alpha(shape, width, height) > 0)
        self.assertFalse(bool(MOD.clean_mask(joined_first)[240, 140]))
        kept = MOD.reviewed_alpha(body, override, width, height, clean=True)
        self.assertEqual(int(kept[240, 140]), 255)
        self.assertEqual(int(kept[70, 70]), 255)
        self.assertEqual(int(kept[150, 10]), 0)

    def test_an_excluded_box_empties_itself_and_leaves_every_other_row_alone(self):
        width, height = 200, 200
        whole = np.full((height, width), 255, dtype=np.uint8)
        cut = MOD.apply_excludes(whole.copy(), [[250, 250, 750, 750]], width, height)
        self.assertEqual(int(cut[100, 100]), 0)
        self.assertEqual(int(cut[50, 150]), 0)      # the box's own far corner
        self.assertEqual(int(cut[49, 49]), 255)
        self.assertEqual(int(cut[151, 151]), 255)
        self.assertEqual(int((cut > 0).sum()), width * height - 101 * 101)

    def test_the_exclusion_runs_last_so_it_takes_a_hand_placed_shape_with_it(self):
        override = MOD.parse_override(
            override_row(
                figures=[],
                shapes=[{"ellipse": [500, 500, 500, 500], "fade_top": None}],
                exclude=[[250, 250, 750, 750]],
            ),
            1,
        )
        alpha = MOD.reviewed_alpha(None, override, 200, 200, clean=True)
        self.assertEqual(int(alpha[100, 100]), 0)     # the shape covers it, and the box still wins
        self.assertEqual(int(alpha[30, 30]), 255)     # the shape is kept where no box touches it
        self.assertEqual(int(alpha[170, 170]), 255)
        self.assertEqual(int(alpha[199, 199]), 0)     # outside the shape, and outside the box


class BuilderRunTest(unittest.TestCase):
    """Runs of the builder with the model call replaced by a box painter, so a row's data is all
    that decides what a mask holds: no checkpoint, no weights, no network."""

    def setUp(self):
        self.calls = []
        self.loaded = []

    def painted(self, rgb, boxes, segmenter, select, slack):
        """SAM replaced by a box painter that also leaves a lake inside every body, so a run that
        cleans and a run that does not cannot answer with the same file."""
        mask = np.zeros((rgb.height, rgb.width), dtype=bool)
        for x1, y1, x2, y2 in boxes:
            left, top = int(x1), int(y1)
            right, bottom = int(round(x2)), int(round(y2))
            mask[top:bottom, left:right] = True
            middle_y, middle_x = (top + bottom) // 2, (left + right) // 2
            mask[middle_y:middle_y + 4, middle_x:middle_x + 4] = False
        self.calls.append({
            "model": segmenter,
            "select": select,
            "scan": (rgb.width, rgb.height),
            "boxes": [[round(value, 2) for value in box] for box in boxes],
        })
        return mask

    def checker(self, model):
        self.loaded.append(model)
        return model

    def build(self, argv):
        with contextlib.ExitStack() as opened:
            opened.enter_context(mock.patch.object(MOD, "sam_union", self.painted))
            opened.enter_context(mock.patch.object(MOD, "load_segmenter", self.checker))
            opened.enter_context(mock.patch.object(MOD, "pick_device", lambda: "cpu"))
            with contextlib.redirect_stdout(io.StringIO()) as spoken:
                code = MOD.main(list(argv))
        self.assertEqual(code, 0)
        return spoken.getvalue()

    def command(self, root, rows, overrides=(), out="out"):
        """The grounding rows, the reviewed rows and the directories a run is given."""
        (root / "rows.jsonl").write_text(jsonl_text(rows), encoding="utf-8")
        (root / "overrides.jsonl").write_text(jsonl_text(overrides), encoding="utf-8")
        return [
            "--jsonl", str(root / "rows.jsonl"),
            "--objects", str(root / "objects"),
            "--out", str(root / out),
            "--overrides", str(root / "overrides.jsonl"),
        ]

    def test_a_reviewed_row_replaces_the_grounding_row_of_its_version(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            scan_file(root / "objects" / "v-one.jpg", 200, 300)
            scan_file(root / "objects" / "v-two.jpg", 200, 300)
            scan_file(root / "objects" / "sharp-one.jpg", 100, 140)
            rows = [card_row("v-one", [CARD_BOX]), card_row("v-two", [CARD_BOX])]
            overrides = [override_row(
                scan_file="sharp-one.jpg",
                sam_model="large",
                figures=[{"label": "head", "box": [0, 0, 500, 500]}],
                shapes=[{"ellipse": [900, 900, 50, 50], "fade_top": None}],
            )]
            spoken = self.build(self.command(root, rows, overrides))

            self.assertEqual(len(self.calls), 2)
            reviewed, plain = self.calls
            self.assertEqual(reviewed["scan"], (100, 140))       # the row's own scan, not the row's
            self.assertEqual(reviewed["boxes"], [[0.0, 0.0, 50.0, 70.0]])
            self.assertEqual(reviewed["model"], LARGE)
            self.assertEqual(plain["scan"], (200, 300))          # the other version is as it was
            self.assertEqual(plain["boxes"], [[50.0, 75.0, 150.0, 225.0]])
            self.assertEqual(plain["model"], MOD.MODEL)
            self.assertEqual(len(self.loaded), len(set(self.loaded)))   # once per checkpoint

            alpha = alpha_of(root / "out" / "v-one.webp")
            self.assertEqual(int(alpha[30, 30]), 255)            # what the reviewed boxes painted
            self.assertEqual(int(alpha[36, 26]), 255)            # the lake the model left is closed
            self.assertEqual(int(alpha[126, 90]), 255)           # the part placed by hand
            self.assertEqual(int(alpha[100, 10]), 0)
            untouched = alpha_of(root / "out" / "v-two.webp")
            self.assertEqual(int(untouched[100, 100]), 255)
            self.assertEqual(int(untouched[151, 101]), 255)      # the grounding row is still cleaned
            self.assertEqual(int(untouched[10, 10]), 0)
            self.assertIn(f"override v-one model={LARGE} figures=1 shapes=1", spoken)
            self.assertNotIn("override v-two", spoken)

    def test_a_reviewed_version_no_grounding_row_carries_is_built_from_its_own_row(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            scan_file(root / "objects" / "v-one.jpg", 200, 300)
            scan_file(root / "objects" / "reviewed.jpg", 400, 560)
            overrides = [override_row(
                version="v-three",
                scan_file="reviewed.jpg",
                sam_model="large",
                figures=[{"label": "shell", "box": [0, 250, 1000, 750]}],
                shapes=[{"ellipse": [500, 900, 100, 100], "fade_top": None}],
            )]
            spoken = self.build(self.command(root, [card_row("v-one", [CARD_BOX])], overrides))
            self.assertEqual([call["scan"] for call in self.calls], [(200, 300), (400, 560)])
            reviewed = self.calls[1]
            self.assertEqual(reviewed["model"], LARGE)
            self.assertEqual(reviewed["boxes"], [[0.0, 140.0, 400.0, 420.0]])
            alpha = alpha_of(root / "out" / "v-three.webp")
            self.assertEqual(int(alpha[281, 201]), 255)          # its boxes, cleaned the row's way
            self.assertEqual(int(alpha[504, 200]), 255)          # the shape it placed by hand
            self.assertEqual(int(alpha[440, 200]), 0)            # between the two, on neither
            self.assertIn(f"override v-three model={LARGE} figures=1 shapes=1", spoken)

    def test_a_run_told_to_ignore_the_rows_builds_every_grounding_row(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            scan_file(root / "objects" / "v-one.jpg", 200, 300)
            scan_file(root / "objects" / "sharp-one.jpg", 100, 140)
            overrides = [override_row(
                scan_file="sharp-one.jpg",
                shapes=[{"ellipse": [900, 900, 50, 50], "fade_top": None}],
            )]
            argv = self.command(root, [card_row("v-one", [CARD_BOX])], overrides) + ["--no-overrides"]
            spoken = self.build(argv)
            self.assertEqual(self.calls[0]["scan"], (200, 300))
            alpha = alpha_of(root / "out" / "v-one.webp")
            self.assertEqual(int(alpha[126, 90]), 255)           # built from the grounding row
            self.assertEqual(int(alpha[270, 180]), 0)            # and the reviewed shape is nowhere
            self.assertNotIn("override v-one", spoken)

    def test_a_reviewed_row_can_send_the_answer_to_a_directory_of_its_own(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            scan_file(root / "objects" / "sharp-one.jpg", 100, 140)
            argv = self.command(
                root,
                [card_row("v-one", [CARD_BOX]), card_row("v-two", [CARD_BOX])],
                [override_row(scan_file="sharp-one.jpg")],
                out="trial",
            ) + ["--only-overrides"]
            self.build(argv)
            self.assertEqual([call["scan"] for call in self.calls], [(100, 140)])
            self.assertEqual(sorted(p.name for p in (root / "trial").iterdir()), ["v-one.webp"])
            self.assertFalse((root / "out").exists())

    def test_the_reviews_are_built_without_the_grounding_file_being_there(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            scan_file(root / "objects" / "v-one.jpg", 200, 300)
            scan_file(root / "objects" / "reviewed.jpg", 100, 140)
            rows = [card_row("v-one", [CARD_BOX])]
            overrides = [override_row(scan_file="reviewed.jpg")]
            argv = self.command(root, rows, overrides) + ["--only-overrides"]
            spoken = self.build(argv)
            self.assertNotIn("no grounding file", spoken)   # the file is there, so it is read as today
            self.calls.clear()
            (root / "rows.jsonl").unlink()
            spoken = self.build(argv + ["--out", str(root / "again")])
            self.assertEqual(spoken.count("no grounding file"), 1)   # said once, and the run goes on
            self.assertEqual([call["scan"] for call in self.calls], [(100, 140)])
            self.assertEqual(sorted(p.name for p in (root / "again").iterdir()), ["v-one.webp"])

    def test_a_run_that_needs_the_grounding_file_is_refused_with_the_step_that_writes_it(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            argv = self.command(root, [card_row("v-one", [CARD_BOX])], [])
            (root / "rows.jsonl").unlink()
            with self.assertRaises(SystemExit) as caught:
                self.build(argv)
            message = str(caught.exception)
            self.assertIn(str(root / "rows.jsonl"), message)
            self.assertIn("scripts/qwen-artwork-figures.py", message)
            self.assertFalse((root / "out").exists())       # refused before anything is written

    def test_a_trial_of_only_reviewed_rows_is_refused_without_a_directory(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "rows.jsonl").write_text(jsonl_text([card_row("v-one", [CARD_BOX])]))
            (root / "overrides.jsonl").write_text(jsonl_text([override_row()]))
            argv = [
                "--only-overrides",
                "--jsonl", str(root / "rows.jsonl"),
                "--objects", str(root / "objects"),
                "--overrides", str(root / "overrides.jsonl"),
            ]
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                MOD.main(argv)

    def test_a_row_can_ask_for_the_other_checkpoint_without_reloading_it(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            scan_file(root / "objects" / "one.jpg", 100, 140)
            scan_file(root / "objects" / "two.jpg", 100, 140)
            scan_file(root / "objects" / "v-three.jpg", 100, 140)
            argv = self.command(root, [card_row("v-three", [CARD_BOX])], [
                override_row(version="v-one", scan_file="one.jpg", sam_model="large"),
                override_row(version="v-two", scan_file="two.jpg", sam_model="large"),
            ])
            spoken = self.build(argv)
            self.assertEqual(self.loaded.count(LARGE), 1)
            self.assertEqual([call["model"] for call in self.calls[1:]], [LARGE, LARGE])
            self.assertIn(f"override v-one model={LARGE} figures=1 shapes=0", spoken)
            self.assertIn(f"override v-two model={LARGE} figures=1 shapes=0", spoken)

    def test_a_row_can_keep_the_largest_candidate_and_the_raw_answer(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            scan_file(root / "objects" / "sharp.jpg", 100, 140)
            overrides = [override_row(
                scan_file="sharp.jpg",
                select="largest",
                clean=False,
                shapes=[{"ellipse": [500, 900, 200, 100], "fade_top": None}],
            )]
            self.build(self.command(root, [], overrides))
            self.assertEqual(self.calls[0]["select"], "largest")
            # A reviewed box is prompted as it was written, and the answer is not cleaned: the lake
            # the model left inside the body stays a lake.
            self.assertEqual(self.calls[0]["boxes"], [[25.0, 35.0, 75.0, 105.0]])
            alpha = alpha_of(root / "out" / "v-one.webp")
            self.assertEqual(int(alpha[40, 40]), 255)
            self.assertEqual(int(alpha[71, 51]), 0)
            self.assertEqual(int(alpha[126, 50]), 255)

    def test_the_flag_moves_a_grounding_row_and_its_absence_leaves_the_row_alone(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            scan_file(root / "objects" / "v-one.jpg", 320, 447)
            scan_file(root / "objects" / "sharp.jpg", 863, 1205)
            (root / "cards.csv").write_text(
                "ct_id,version,image,layout\n11,v-one,v-one.jpg,bleed\n12,v-one,sharp.jpg,bleed\n",
                encoding="utf-8",
            )
            argv = self.command(root, [card_row("v-one", [CARD_BOX])], [], out="plain")
            self.build(argv + ["--cards", str(root / "cards.csv")])
            self.assertEqual(self.calls[0]["scan"], (320, 447))
            self.calls.clear()
            spoken = self.build(argv + [
                "--out", str(root / "sharp"), "--sharpest-scan", "--cards", str(root / "cards.csv"),
            ])
            self.assertEqual(self.calls[0]["scan"], (863, 1205))
            # The same thousandths of the card, on the scan that holds more of them.
            self.assertEqual(self.calls[0]["boxes"], [[215.75, 301.25, 647.25, 903.75]])
            self.assertIn("sharpest scan switched=1", spoken)

    def test_a_reviewed_scan_is_not_replaced_by_a_sharper_printing(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            scan_file(root / "objects" / "v-one.jpg", 320, 447)
            scan_file(root / "objects" / "reviewed.jpg", 500, 700)
            scan_file(root / "objects" / "sharp.jpg", 863, 1205)
            (root / "cards.csv").write_text(
                "ct_id,version,image,layout\n"
                "11,v-one,v-one.jpg,bleed\n12,v-one,sharp.jpg,bleed\n"
                "13,v-one,reviewed.jpg,bleed\n",
                encoding="utf-8",
            )
            argv = self.command(
                root, [card_row("v-one", [CARD_BOX])],
                [override_row(scan_file="reviewed.jpg")], out="both",
            ) + ["--sharpest-scan", "--cards", str(root / "cards.csv")]
            spoken = self.build(argv)
            self.assertEqual(self.calls[0]["scan"], (500, 700))
            self.assertIn("sharpest scan switched=0", spoken)


class SharpestScanTest(unittest.TestCase):
    def test_the_printing_with_the_most_pixels_is_the_one_built_from(self):
        with tempfile.TemporaryDirectory() as tmp:
            objects = Path(tmp)
            scan_file(objects / "blurry.jpg", 320, 447)
            scan_file(objects / "sharp.jpg", 863, 1205)
            self.assertEqual(
                MOD.sharpest_scan(objects, "blurry.jpg", ["blurry.jpg", "sharp.jpg"]), "sharp.jpg"
            )

    def test_an_equal_printing_does_not_move_the_build(self):
        with tempfile.TemporaryDirectory() as tmp:
            objects = Path(tmp)
            scan_file(objects / "blurry.jpg", 320, 447)
            scan_file(objects / "other.jpg", 320, 447)
            self.assertEqual(
                MOD.sharpest_scan(objects, "blurry.jpg", ["other.jpg", "blurry.jpg"]), "blurry.jpg"
            )

    def test_a_scan_that_is_missing_or_unreadable_is_no_candidate(self):
        with tempfile.TemporaryDirectory() as tmp:
            objects = Path(tmp)
            scan_file(objects / "blurry.jpg", 320, 447)
            (objects / "gone.jpg").write_bytes(b"nothing of an image")
            self.assertEqual(
                MOD.sharpest_scan(objects, "blurry.jpg", ["gone.jpg", "missing.jpg"]), "blurry.jpg"
            )
            self.assertEqual(MOD.sharpest_scan(objects, "blurry.jpg", []), "blurry.jpg")

    def test_a_card_list_names_a_versions_printings_and_a_missing_one_names_none(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            listed = root / "cards.csv"
            listed.write_text(
                "ct_id,version,image,layout\n"
                "11,v-one,blurry.jpg,bleed\n"
                "12,v-one,sharp.jpg,bleed\n"
                "13,v-two,other.jpg,window\n"
                "14,v-two,,window\n",
                encoding="utf-8",
            )
            self.assertEqual(
                MOD.version_scans(listed), {"v-one": ["blurry.jpg", "sharp.jpg"], "v-two": ["other.jpg"]}
            )
            self.assertEqual(MOD.version_scans(None), {})
            self.assertEqual(MOD.version_scans(root / "absent.csv"), {})


if __name__ == "__main__":
    unittest.main()
