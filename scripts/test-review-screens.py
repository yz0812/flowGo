"""Offline negative cases for the screen review matrix. Never edit captured frames."""
from hashlib import sha256
import json
from pathlib import Path
import runpy
import tempfile
import unittest
from PIL import Image


review = runpy.run_path(str(Path(__file__).with_name("review-screens.py")))
read_layout = review["read_layout"]
verify_record = review["verify_record"]


class ThemeMatrix(unittest.TestCase):
    def test_contrast_pair_requires_same_focus_and_keeps_position_deltas(self):
        groups = {
            ("accent", "detail-recovery", False): {"light-green-100": dict(file="base", logical=[100, 90])},
            ("overlay", "recovery", True): {"hc-light-100": dict(file="contrast", logical=[100, 90])},
        }
        control = dict(label="Reset", focus=True, role="Button", rect=[5, 6, 15, 30])
        rows = {"base": [control], "contrast": [control | dict(rect=[5, 11, 15, 35])]}
        stats, problems = {}, []
        shifts = review["compare_contrast"](groups, rows, stats, problems)
        self.assertEqual(len(problems), 1)
        self.assertIn("geometry", problems[0][1])
        self.assertEqual(shifts[0]["delta"], [0, 5, 0, 5])
        self.assertEqual(stats["contrast_controls"], 1)
        rows["contrast"] = [control | dict(rect=[3, 8, 17, 28])]
        problems = []
        self.assertEqual(review["compare_contrast"](groups, rows, stats, problems), [])
        self.assertEqual(problems, [])
        for change in (dict(label="Other"), dict(focus=False), dict(role="TextInput")):
            rows["contrast"] = [control | change]
            problems = []
            review["compare_contrast"](groups, rows, stats, problems)
            self.assertEqual(len(problems), 1)
        del groups["accent", "detail-recovery", False]
        with self.assertRaises(ValueError):
            review["contrast_pairs"](groups)

    def test_contrast_pair_keeps_locales_separate(self):
        groups = {
            ("accent", "home", False): {}, ("overlay", "home", True): {},
            ("accent-en", "home", False): {}, ("accent-en", "home", True): {},
        }
        self.assertEqual(review["contrast_pairs"](groups), {
            "home": ("accent", "home"), "en-home": ("accent-en", "home")
        })
        del groups["accent-en", "home", False]
        with self.assertRaises(ValueError):
            review["contrast_pairs"](groups)

    def test_contrast_palette_requires_both_colors_and_correct_polarity(self):
        check = review["check_contrast_palette"]
        image = Image.new("RGB", (12, 10), "white")
        with self.assertRaises(ValueError):
            check(image, "hc-light-100", "missing ink")
        image.putpixel((4, 4), (0, 0, 0))
        check(image, "hc-light-100", "light")
        with self.assertRaises(ValueError):
            check(image, "hc-dark-100", "wrong mode")
        image.putpixel((4, 4), (0, 0, 128))
        with self.assertRaises(ValueError):
            check(image, "hc-light-100", "accent alone")

    def test_contrast_dot_colors_do_not_override_saved_selection(self):
        labels = ["默认绿，已选中", "靛蓝", "紫罗兰", "琥珀", "Windows 强调色"]
        controls = [dict(role="Button", label=name, rect=[x, 30, x+20, 54])
                    for name, x in zip(labels, range(0, 100, 20))]
        with tempfile.TemporaryDirectory() as folder:
            for mode, foreground in [("light", "black"), ("dark", "white")]:
                for scale in (100, 150, 200):
                    path = Path(folder) / f"accent-settings-hc-{mode}-{scale}.png"
                    image = Image.new("RGB", (scale, scale), foreground)
                    image.save(path)
                    review["check_accent"](path.stem, controls)
                    review["check_swatch"](path, controls)
                    with self.assertRaises(ValueError):
                        review["check_swatch"](path, controls[:-1])
                    image.putpixel((int(90 * scale / 100), int(11 * scale / 100)), (0, 120, 212))
                    image.save(path)
                    with self.assertRaises(ValueError):
                        review["check_swatch"](path, controls)

    def test_selected_accent_needs_matching_pixels_at_each_scale(self):
        with tempfile.TemporaryDirectory() as folder:
            for scale in (100, 150, 200):
                path = Path(folder) / f"accent-en-narrow1-dark-indigo-{scale}.png"
                control = dict(role="TextInput", label="Custom accent", rect=[4, 4, 30, 36])
                sample = Image.new("RGB", (scale, scale), (159, 181, 255))
                sample.save(path)
                review["check_swatch"](path, [control])
                with self.assertRaises(ValueError):
                    review["check_swatch"](path, [])
                sample.putpixel((int(47 * scale / 100), int(20 * scale / 100)), (121, 219, 141))
                sample.save(path)
                with self.assertRaises(ValueError):
                    review["check_swatch"](path, [control])

    def test_english_needs_all_twelve_variants_and_distinct_modes(self):
        groups = {
            (prefix, state, hc): {
                key: dict(logical=[100, 80], width=100, height=80, file=state, pixels=(state, key))
                for key in (review["HIGH"] if hc else review["NORMAL"])
            }
            for (prefix, hc), states in review["SCENES"].items() for state in states
        }
        review["validate"](groups)
        high = {review["scene_name"](prefix, state, hc) for (prefix, state, hc) in groups if hc}
        expected = review["OVERLAYS"] | (review["PAGES"] - {"detail-recovery"}) | {"recovery"}
        expected.update("en-" + state for state in review["EN_PAGES"])
        self.assertEqual(high, expected)
        self.assertEqual(len(groups["accent-en", "page1", True]), 6)
        self.assertEqual(len(high), sum(hc for _, _, hc in groups))
        page = groups["accent-en", "page1", False]
        self.assertEqual(len(page), 12)
        variant = "dark-indigo-150"
        row = page.pop(variant)
        with self.assertRaises(ValueError):
            review["validate"](groups)
        page[variant] = row
        for copy in ("light-indigo-150", "dark-green-150"):
            row["pixels"] = page[copy]["pixels"]
            with self.assertRaises(ValueError):
                review["validate"](groups)
        self.assertIsNone(review["PATTERN"].fullmatch("accent-en-page1-dark-150"))

    def test_appearance_requires_matching_selected_accent(self):
        for page, green, indigo, suffix in [
            ("accent-settings", "默认绿", "靛蓝", "，已选中"),
            ("accent-narrow", "默认绿", "靛蓝", "，已选中"),
            ("accent-en-page1", "Default green", "Indigo", ", selected"),
            ("accent-en-narrow1", "Default green", "Indigo", ", selected"),
        ]:
            frame = f"{page}-dark-indigo-150"
            controls = [dict(label=green), dict(label=indigo + suffix)]
            review["check_accent"](frame, controls)
            for labels in [[green, indigo], [green + suffix, indigo], [green + suffix, indigo + suffix]]:
                with self.assertRaises(ValueError):
                    review["check_accent"](frame, [dict(label=s) for s in labels])


class ScreenReview(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.png = Path(directory.name) / "test.png"
        self.png.write_bytes(b"frame")
        self.record = dict(logical=[100, 80], sha256=sha256(b"frame").hexdigest())
        self.layout = self.png.with_suffix(".layout.json")
        self.button = dict(role="Button", label="Save", rect=[0, 0, 52, 32], focus=True)

    def write(self, controls, **fields):
        layout = dict(frame="test", size=[100, 80], controls=controls)
        layout.update(fields)
        self.layout.write_text(json.dumps(layout), encoding="utf8")

    def test_invalid_controls_even_if_every_variant_matches(self):
        for case in ([], [None], [self.button] * 2, *[
            [self.button | override] for override in [
                dict(role=""), dict(label=" "), dict(label=None), dict(focus="false"),
                dict(rect=None), dict(rect=[0, 0, 50]), dict(rect=[True, 0, 50, 32]),
                dict(rect=[0, 0, float("nan"), 32]),
            ]
        ]):
            with self.subTest(controls=case), self.assertRaises(ValueError):
                self.write(case)
                read_layout(self.png, self.record)

    def test_frame_and_dimensions_must_match(self):
        for fields in [dict(frame="other"), dict(size=[101, 80])]:
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                self.write([self.button], **fields)
                read_layout(self.png, self.record)

    def test_changed_files_after_review(self):
        self.write([self.button])
        self.assertEqual(read_layout(self.png, self.record), [self.button])
        verify_record(self.png, self.record)
        self.write([self.button | dict(label="Retry")])
        with self.assertRaisesRegex(ValueError, "test.layout.json"):
            verify_record(self.png, self.record)
        self.write([self.button])
        self.png.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "test.png"):
            verify_record(self.png, self.record)

    def test_scroll_must_reveal_the_whole_control_above_the_footer(self):
        check = review["scroll_step"]
        scroll = dict(step=2, viewport=[10, 70], rect=[0, 38, 52, 70])
        row = self.button | dict(focus=False, rect=[0, 56, 52, 88], scroll=scroll)
        self.assertEqual(check(row, [100, 80]), 2)
        self.assertEqual(check(row | dict(rect=[0, 44, 52, 76]), [100, 80]), 2)
        for bad in (None, {}, scroll | dict(step=True), scroll | dict(viewport=[10, 81]),
                    scroll | dict(rect=[0, 39, 52, 71]), scroll | dict(rect=[0, 4, 52, 36]),
                    scroll | dict(rect=[0, 38, 42, 70]), scroll | dict(rect=[0, 38, 52, 50])):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                check(row | dict(scroll=bad), [100, 80])
        with self.assertRaises(ValueError):
            check(row | dict(focus=True), [100, 80])

    def test_scroll_comparison_requires_matching_steps_and_visible_region(self):
        delta = review["scroll_delta"]
        first = dict(step=1, viewport=[10, 70], rect=[0, 38, 52, 70])
        row = dict(scroll=first)
        self.assertIsNone(delta({}, {}))
        for other in ({}, dict(scroll=first | dict(step=2)),
                      dict(scroll=first | dict(viewport=[10, 68]))):
            with self.assertRaises(ValueError):
                delta(row, other)
        for offset in (0.5, 2, 3):
            self.assertEqual(delta(row, dict(scroll=first | dict(rect=[0, 38-offset, 52, 70-offset]))),
                             offset)

    def test_scroll_image_must_be_distinct_and_stay_unchanged(self):
        capture = self.png.with_name("scroll-1-test.png")
        self.record.update(width=100, height=80, pixels="base")
        scroll = dict(step=1, viewport=[10, 70], rect=[0, 38, 52, 70])
        row = self.button | dict(focus=False, rect=[0, 56, 52, 88], scroll=scroll)
        self.write([row])
        im = Image.new("RGB", (100, 80), "white")
        im.save(capture)
        with self.assertRaises(ValueError):
            read_layout(self.png, self.record)
        im.paste("black", (0, 38, 52, 70))
        im.save(capture)
        with self.assertRaises(ValueError):
            read_layout(self.png, self.record | dict(pixels=sha256(im.tobytes()).hexdigest()))
        read_layout(self.png, self.record)
        verify_record(self.png, self.record)
        capture.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "scroll-1-test"):
            verify_record(self.png, self.record)

    def test_guide_feedback_must_fit_above_navigation(self):
        self.png = self.png.with_name("accent-en-guide-perm-denied-light-green-100.png")
        self.layout = self.png.with_suffix(".layout.json")
        buttons = [self.button | dict(label="Skip", rect=[0, 48, 48, 80]),
                   self.button | dict(label="Next", rect=[52, 48, 100, 80], focus=False)]
        warning = dict(text="Access denied", rect=[0, 10, 100, 48])
        self.write(buttons, frame=self.png.stem, guide_text=[warning])
        read_layout(self.png, self.record)
        for controls, texts in [
            (buttons[:1], [warning]), (buttons, []), (buttons, [warning | dict(text="OK")]),
            (buttons, [warning | dict(rect=[0, 10, 100, 49])]),
            (buttons, [warning | dict(rect=[0, -1, 100, 48])]),
            (buttons, [warning | dict(rect=[0, 10, 100, None])]),
        ]:
            with self.subTest(controls=controls, texts=texts), self.assertRaises(ValueError):
                self.write(controls, frame=self.png.stem, guide_text=texts)
                read_layout(self.png, self.record)


if __name__ == "__main__":
    unittest.main()
