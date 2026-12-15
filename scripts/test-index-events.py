"""Exercise positive and incomplete evidence without access to a volume journal."""
from pathlib import Path
import runpy
from tempfile import TemporaryDirectory
import unittest

probe = runpy.run_path(str(Path(__file__).with_name("review-index-events.py")))
restart = probe["restart"]
timings = probe["timings"]


def journal_run():
    return [
        dict(requested_journal="true", checkpoint="true", entries="1002", walk_match="true"),
        *(dict(operation=op, continuous_journal="true", gap="false", walk_match="true")
          for op in probe["OPERATIONS"]),
        dict(no_duplicate_history="true", walk_match="true"),
    ]


class IndexEvents(unittest.TestCase):
    def test_subtrees_require_two_volumes_both_modes_and_all_stages(self):
        lines = ["distinct_volumes=true files_per_root=1000"]
        for drive in ("C", "F"):
            for mode in ("false", "true"):
                for stage, entries, events, hits in (("reuse", 1005, 4, 2), ("out", 1003, 2, 1),
                                                     ("back", 1005, 2, 2)):
                    lines.append(f"drive={drive} requested_journal={mode} stage={stage} entries={entries} "
                                 f"events={events} continuous_journal={mode} gap={'false' if mode == 'true' else 'true'} "
                                 f"walk_match=true hits_verified={hits}")
                lines.append("idle_restart=true no_duplicate_history=true walk_match=true")
        with TemporaryDirectory() as directory:
            prefix = Path(directory) / "probe"
            text = "\n".join(lines)
            for i in (1, 2, 3):
                path = Path(f"{prefix}-tree-{i}.log")
                path.write_text(text, encoding="utf-8")
            result = probe["review_trees"](prefix)
            self.assertEqual(result["journal"], dict(requested=18, continuous=18, gaps=0))
            self.assertEqual(result["hits_verified"], 60)
            fallback = text.replace("continuous_journal=true gap=false", "continuous_journal=false gap=true")
            path.write_text(fallback, encoding="utf-8")
            self.assertEqual(probe["review_trees"](prefix)["journal"]["gaps"], 6)
            for invalid in (text.replace("distinct_volumes=true", "distinct_volumes=false"),
                            text.replace("drive=F", "drive=C"), text.replace("stage=out", "stage=back"),
                            text.replace("events=4", "events=3"), text.replace("hits_verified=1", "hits_verified=0"),
                            text.replace("no_duplicate_history=true", "no_duplicate_history=false"),
                            text.replace("continuous_journal=true gap=false", "continuous_journal=false gap=true", 1),
                            "\n".join(lines[:-1])):
                path.write_text(invalid, encoding="utf-8")
                with self.assertRaises(ValueError):
                    probe["review_trees"](prefix)

    def test_reuse_report_distinguishes_changed_creation_time(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "reuse.log"
            path.write_text(
                "stable_id=true birth_time_changed=true inherited_deleted_time=true events=[Added, Removed]\n"
                + "".join(f"reused_source=true requested_journal={mode} renamed=1 added=1 "
                          "walk_match=true no_duplicate_history=true\n" for mode in ("false", "true")),
                encoding="utf-8-sig")
            data = probe["rows"](path)
        probe["reuse_check"](data)
        data[0]["events"] = "[Renamed]"
        with self.assertRaises(ValueError):
            probe["reuse_check"](data)
        data[0]["birth_time_changed"] = "false"
        probe["reuse_check"](data)
        with self.assertRaises(ValueError):
            probe["reuse_check"](data[:-1])

    def test_request_without_checkpoint_is_not_continuity(self):
        data = journal_run()
        self.assertEqual(restart(data, True), 4)
        data[0]["checkpoint"] = "false"
        with self.assertRaises(ValueError):
            restart(data, True)
        for row in data[1:-1]:
            row.update(continuous_journal="false", gap="true")
        self.assertEqual(restart(data, True), 0)
        data[-2]["gap"] = "false"
        with self.assertRaises(ValueError):
            restart(data, True)

    def test_partial_replay_preserves_the_gap(self):
        data = journal_run()
        for row in data[3:-1]:
            row.update(continuous_journal="false", gap="true")
        self.assertEqual(restart(data, True), 2)
        data[-2].update(continuous_journal="true", gap="false")
        with self.assertRaises(ValueError):
            restart(data, True)

    def test_wrong_mode_duplicate_walk_or_history(self):
        with self.assertRaises(ValueError):
            restart(journal_run(), False)
        for index, field, value in ((2, "operation", "create"), (4, "walk_match", "false"),
                                    (-1, "no_duplicate_history", "false")):
            data = journal_run()
            data[index][field] = value
            with self.assertRaises(ValueError):
                restart(data, True)

    def test_missing_samples_and_late_results(self):
        data = [
            dict(dataset="1", rounds="3", warmup="20", samples="200", unit="us"),
            dict(history="true", files="1000", backend="directory_notifications"),
            *(dict(round=str(i), operation=op, n="50", p50_us="100", p95_us="200",
                   p99_us="1000000", peak_us="1000000", above_1s="0")
              for i in probe["ROUNDS"] for op in probe["OPERATIONS"]),
            dict(gap="true", history_rows="1485"),
        ]
        self.assertEqual(timings(data, True)["samples"], 600)
        data[2].update(peak_us="1000001", above_1s="1")
        self.assertEqual(timings(data, True)["above_1s"], 1)
        data.pop(3)
        with self.assertRaises(ValueError):
            timings(data, True)


if __name__ == "__main__":
    unittest.main()
