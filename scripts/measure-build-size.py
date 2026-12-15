"""Compare the local Windows launcher with isolated size experiments.

Never launch the desktop. Only --queries runs the synthetic query_probe.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import struct
import subprocess


ROOT = Path(__file__).resolve().parents[1]
TARGET = ROOT / "target"
EXPERIMENTS = {"size-fat": 'lto="fat"', "size-z": 'opt-level="z"'}


def inspect(data):
    """Report section sizes on disk, not virtual sizes or process memory."""
    if len(data) < 64 or data[:2] != b"MZ":
        raise ValueError("missing DOS header")
    pe = struct.unpack_from("<I", data, 60)[0]
    if pe + 24 > len(data) or data[pe:pe + 4] != b"PE\0\0":
        raise ValueError("missing PE header")
    arch, count, stamp, optional = struct.unpack_from("<HHI8xH", data, pe + 4)
    start = pe + 24 + optional
    end = start + count * 40
    if arch != 0x8664 or not count or end > len(data):
        raise ValueError("expected x64 section table")
    sections = {}
    ranges = []
    for at in range(start, end, 40):
        raw, virtual, size, offset = struct.unpack_from("<8sI4xII", data, at)
        name = raw.rstrip(b"\0").decode("ascii")
        if name in sections or (size and (offset < end or offset + size > len(data))):
            raise ValueError("invalid section " + name)
        if size:
            ranges.append((offset, offset + size))
        sections[name] = size
        if name == ".text":
            code_end = virtual
    ranges.sort()
    if not sections.get(".text") or any(b > c for (_, b), (c, _) in zip(ranges, ranges[1:])):
        raise ValueError("missing code or overlapping sections")
    return dict(bytes=len(data), sha256=hashlib.sha256(data).hexdigest().upper(),
                sections=sections, other_bytes=len(data) - sum(sections.values())), stamp, code_end


def check_map(path, stamp, code_end):
    # A stale map from a previous run must not be presented as fresh evidence.
    with path.open(encoding="utf8", errors="replace") as f:
        header = f.read(8192)
    recorded = re.search(r"Timestamp is ([\da-fA-F]+)", header)
    sections = re.findall(r" 0001:(\w{8})\s+(\w{8})H\s+\.text\S*\s+CODE", header)
    if not recorded or int(recorded[1], 16) != stamp or not sections or max(
        int(offset, 16) + int(length, 16) for offset, length in sections
    ) != code_end:
        raise ValueError(f"link map does not match the executable: {path.name}")


def cargo(command, profile, *options):
    config = []
    if profile != "release":
        config = ["--config", f'profile.{profile}.inherits="release"',
                  "--config", f"profile.{profile}.{EXPERIMENTS[profile]}"]
    subprocess.run(["cargo", command, *config, "--profile", profile, "--locked",
                    "--offline", "-j", "1", "-p", "flowgo-app", *options],
                   cwd=ROOT, check=True)


def compare_queries(profile, count):
    """Time the production paths using the same fixtures, outside the build."""
    modes = [("apps",), ("render",), ("files", "1000000")]
    if count == 10_000_000:
        modes.append(("files", str(count)))
    builds = ("release", profile)
    for name in builds:
        cargo("build", name, "--example", "query_probe")
    reports = {}
    for mode in modes:
        key = "-".join(mode)
        reports[key] = {}
        baseline = None
        for name in builds:
            exe = TARGET / name / "examples/query_probe.exe"
            run = subprocess.run([str(exe), *mode], cwd=ROOT, capture_output=True,
                                 text=True, encoding="utf8", errors="replace")
            log = TARGET / f"query-{name}-{key}.log"
            log.write_text(run.stdout + run.stderr, encoding="utf8")
            if run.returncode:
                raise RuntimeError(f"query_probe failed, see {log}")
            rows = re.findall(r"^round=(\d+) n=200 p50_us=\d+ p95_us=(\d+) ", run.stdout, re.M)
            counts = re.findall(r"^first=(\S+) us=\d+ matches=(\d+)$", run.stdout, re.M)
            rendering = mode[0] == "render"
            if [n for n, _ in rows] != ["1", "2", "3"] * (2 if rendering else 1):
                raise ValueError(f"incomplete rounds in {log}")
            if not rendering and (len(counts) != 8 or len(dict(counts)) != 8):
                raise ValueError(f"incomplete queries in {log}")
            fixture = re.findall(r"^(?:dataset|mode)=.*$", run.stdout, re.M), counts
            if baseline is not None and baseline != fixture:
                raise ValueError(f"fixture or hit counts differ in {log}")
            baseline = fixture
            values = [int(v) for _, v in rows]
            reports[key][name] = ({"input_p95_us": values[:3], "scroll_p95_us": values[3:]}
                                  if rendering else {"p95_us": values})
    return reports


def compare(profile, build, queries=None):
    base_path = TARGET / "release/flowgo.exe"
    base, _, _ = inspect(base_path.read_bytes())
    link_map = TARGET / f"flowgo-{profile}.map"
    if build:
        cargo("rustc", profile, "--bin", "flowgo", "--", "-C", f"link-arg=/MAP:{link_map}")
    trial, stamp, code_end = inspect((TARGET / profile / "flowgo.exe").read_bytes())
    check_map(link_map, stamp, code_end)
    result = {"release": base, profile: trial, "override": EXPERIMENTS[profile],
              "delta_bytes": trial["bytes"] - base["bytes"],
              "excess_over_10_mb": max(0, trial["bytes"] - 10_000_000)}
    if queries:
        result["queries"] = compare_queries(profile, queries)
    for name in ("release", profile):
        digest = hashlib.sha256((TARGET / name / "flowgo.exe").read_bytes()).hexdigest()
        if digest.upper() != result[name]["sha256"]:
            raise ValueError(f"{name} binary changed during comparison")
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", choices=EXPERIMENTS)
    parser.add_argument("--build", action="store_true", help="build the comparison profile first")
    parser.add_argument("--queries", type=int, choices=(1_000_000, 10_000_000),
                        help="also benchmark apps, offscreen rendering and up to this many paths")
    args = parser.parse_args()
    print(json.dumps(compare(args.profile, args.build, args.queries), indent=2))
