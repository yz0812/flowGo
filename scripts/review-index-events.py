"""Summarize the Release events probe logs. Never infer a USN replay from a request."""
import argparse
import json
from pathlib import Path
import re

OPERATIONS = ("create", "rename", "move", "delete")
ROUNDS = range(1, 4)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def rows(path):
    result = []
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        pairs = re.findall(r"(?:^| )(\w+)=(\[[^]]*\]|\S+)", line)
        require(pairs and len(pairs) == len(dict(pairs)), f"{path}: unexpected line {line!r}")
        result.append(dict(pairs))
    return result


def restart(data, journal):
    baseline, *changes, idle = data
    require(baseline["requested_journal"] == str(journal).lower()
            and baseline["checkpoint"] in ("true", "false")
            and baseline["entries"] == "1002", "wrong restart baseline")
    require(all(r["walk_match"] == "true" for r in data)
            and idle["no_duplicate_history"] == "true", "walk or history mismatch")
    require(tuple(r["operation"] for r in changes) == OPERATIONS, "missing or repeated mutation")
    possible = journal and baseline["checkpoint"] == "true"
    require(journal or baseline["checkpoint"] == "false", "unexpected ordinary checkpoint")
    count = 0
    for row in changes:
        continuous = row["continuous_journal"]
        if continuous == "true":
            require(possible and row["gap"] == "false", "unsubstantiated journal continuity")
            count += 1
        else:
            require(continuous == "false" and row["gap"] == "true", "missing history gap")
            possible = False  # The probe retains its gap flag across restarts.
    return count


def duration_range(data, key):
    values = [int(r[key]) for r in data]
    require(min(values) >= 0, f"negative {key}")
    return [min(values), max(values)]


def reuse_check(data):
    target, *sources = data
    expected = {"true": "[Added, Removed]", "false": "[Renamed]"}
    require(target["stable_id"] == "true"
            and target["events"] == expected[target["birth_time_changed"]],
            "inconsistent destination identity")
    require(sources == [dict(reused_source="true", requested_journal=mode, renamed="1",
                             added="1", walk_match="true", no_duplicate_history="true")
                        for mode in ("false", "true")], "incomplete name reuse comparison")


def timings(data, history):
    require(len(data) == 15, "expected a header, mode, 12 timing rows and a restart summary")
    header, mode, *samples, reopened = data
    require(header == dict(dataset="1", rounds="3", warmup="20", samples="200", unit="us")
            and mode["history"] == str(history).lower() and mode["files"] == "1000"
            and mode["backend"] == "directory_notifications", "wrong timing workload")
    require(reopened["gap"] == "true" and int(reopened["history_rows"]) >= 0
            and (int(reopened["history_rows"]) > 0) == history,
            "wrong reopened history")
    expected = [(str(n), op, "50") for n in ROUNDS for op in OPERATIONS]
    require([(r["round"], r["operation"], r["n"]) for r in samples] == expected,
            "incomplete or repeated timing samples")
    for row in samples:
        peak, slow = int(row["peak_us"]), int(row["above_1s"])
        require(0 <= int(row["p50_us"]) <= int(row["p95_us"]) <= int(row["p99_us"]) <= peak
                and 0 <= slow <= 50 and (peak > 1_000_000) == (slow > 0), "inconsistent latency statistics")
    return dict(samples=sum(int(r["n"]) for r in samples),
                above_1s=sum(int(r["above_1s"]) for r in samples),
                peak_us=max(int(r["peak_us"]) for r in samples),
                p95_us={op: duration_range([r for r in samples if r["operation"] == op], "p95_us")
                        for op in OPERATIONS})


def review_trees(prefix):
    drives = None
    count = continuous = verified = idle = events = 0
    for i in ROUNDS:
        data = rows(Path(f"{prefix}-tree-{i}.log"))
        require(len(data) == 17 and data[0] == dict(distinct_volumes="true", files_per_root="1000"),
                "expected two distinct volumes and four tree probes")
        observed = [data[1]["drive"], data[9]["drive"]]
        require(len(set(observed)) == 2 and all(re.fullmatch("[A-Z]", d) for d in observed)
                and (drives is None or drives == observed), "inconsistent drives")
        drives = observed
        for group in range(4):
            start = 1 + 4 * group
            journal = group % 2 == 1
            possible = journal
            for offset, (stage, hits) in enumerate([("reuse", 2), ("out", 1), ("back", 2)]):
                row = data[start + offset]
                require(row["drive"] == drives[group // 2] and row["stage"] == stage
                        and row["requested_journal"] == str(journal).lower()
                        and row["walk_match"] == "true" and int(row["hits_verified"]) == hits
                        and int(row["entries"]) == (1003 if stage == "out" else 1005)
                        and int(row["events"]) == (4 if stage == "reuse" else 2),
                        f"inconsistent subtree evidence at {stage}")
                if row["continuous_journal"] == "true":
                    require(possible and row["gap"] == "false", "unsubstantiated tree continuity")
                    continuous += 1
                else:
                    require(row["continuous_journal"] == "false" and row["gap"] == "true",
                            "unreported subtree history gap")
                    possible = False
                count += 1
                events += int(row["events"])
                verified += hits
            require(data[start + 3] == dict(idle_restart="true", no_duplicate_history="true", walk_match="true"),
                    "missing idle restart or duplicate subtree history")
            idle += 1
    return dict(drives=drives, mutations=count, subtree_events=events, hits_verified=verified,
                idle_restarts=idle, journal=dict(requested=count // 2, continuous=continuous,
                                               gaps=count // 2 - continuous))


def review(prefix):
    def read(suffix):
        return rows(Path(f"{prefix}-{suffix}.log"))

    result = {}
    for name in ("restart", "journal"):
        runs = [read(f"{name}-{i}") for i in ROUNDS]
        count = sum(restart(run, name == "journal") for run in runs)
        changes = [row for run in runs for row in run[1:-1]]
        result[name] = dict(mutations=len(changes), continuous=count,
                            gaps=len(changes) - count,
                            initial_us=duration_range([run[0] for run in runs], "initial_us"),
                            restart_us=duration_range(changes, "restart_us"),
                            idle_restart_us=duration_range([run[-1] for run in runs], "idle_restart_us"))
    paused = []
    expected_stages = ("initial one_volume live_create concurrent_rename pause paused_replacement "
                       "paused_return resume identity_changed online_change offline_restart purge "
                       "original_returned exclude").split()
    for i in ROUNDS:
        header, *steps, end = read(f"multi-{i}")
        require(header == dict(distinct_volumes="true", roots="2", files_per_root="1000")
                and end == dict(walk_match="true", simulated_root_replacement="true",
                                physical_remount="false"), "missing two-volume comparison")
        require(steps.count({"stable_offline_retry": "true"}) == 1, "missing offline retry")
        stages = {r["stage"]: r for r in steps if "stage" in r}
        require(len(stages) == len(steps) - 1 and list(stages) == expected_stages, "inconsistent stages")
        require(len({stages[k]["history"] for k in ("pause", "paused_replacement", "paused_return")})
                == 1, "paused history changed")
        for stage, expected in (("pause", "2006"), ("paused_replacement", "1003"),
                                ("paused_return", "1003"), ("resume", "2006"), ("exclude", "2003")):
            require(stages[stage]["visible"] == expected, f"unexpected visibility at {stage}")
        paused.append(stages["paused_replacement"])
        reuse_check(read(f"reuse-{i}"))
    result["two_volumes"] = dict(runs=len(paused), physical_remount=False,
                                 paused_replacement_us=duration_range(paused, "elapsed_us"))
    for name in ("ordinary", "history"):
        result[name] = timings(read(name), name == "history")
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("prefix", help="path before -journal-1.log etc.")
    parser.add_argument("--tree", action="store_true", help="review only the three -tree-N.log subtree runs")
    parser.add_argument("--require-journal", action="store_true",
                        help="fail if any requested journal replay had a gap")
    args = parser.parse_args()
    try:
        report = review_trees(args.prefix) if args.tree else review(args.prefix)
    except (KeyError, ValueError, OSError) as error:
        parser.error(f"invalid probe logs: {error}")
    print(json.dumps(report, indent=2))
    if args.require_journal and report["journal"]["gaps"]:
        parser.exit(1, "Continuous journal replay not demonstrated for every mutation.\n")
